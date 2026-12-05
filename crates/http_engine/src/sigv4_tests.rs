//! AWS Signature v4 against the AWS signing test suite: the cases checked in under
//! `tests/fixtures/sigv4/` (provenance in that directory's README).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use api_model::{AwsSigV4Auth, Method};
use serde_json::Value;

use super::{SigningOptions, sign};
use crate::request::{Header, RequestBody, ResolvedRequest, SendSettings};

/// One suite case, read at compile time so the tests do no IO.
struct SuiteCase {
    context: &'static str,
    request: &'static str,
    canonical_request: &'static str,
    signed_request: &'static str,
}

macro_rules! suite_case {
    ($name:literal) => {
        SuiteCase {
            context: include_str!(concat!("../tests/fixtures/sigv4/", $name, "/context.json")),
            request: include_str!(concat!("../tests/fixtures/sigv4/", $name, "/request.txt")),
            canonical_request: include_str!(concat!(
                "../tests/fixtures/sigv4/",
                $name,
                "/header-canonical-request.txt"
            )),
            signed_request: include_str!(concat!(
                "../tests/fixtures/sigv4/",
                $name,
                "/header-signed-request.txt"
            )),
        }
    };
}

/// Every suite case signs at `2015-08-30T12:36:00Z`; `context.json` is checked to say so.
const SUITE_TIMESTAMP: &str = "2015-08-30T12:36:00Z";
const SUITE_UNIX_SECONDS: u64 = 1_440_938_160;

/// A request file split into its request line, its header fields and its body.
struct ParsedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

fn parse_request(text: &str) -> ParsedRequest {
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let mut lines = head.lines();
    let request_line = lines.next().expect("request line");
    let mut parts = request_line.split(' ');
    let method = parts.next().expect("method").to_string();
    let path = parts.next().expect("path").to_string();
    let headers = lines
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (name, value) = line.split_once(':').expect("header field");
            (name.to_string(), value.to_string())
        })
        .collect();
    ParsedRequest {
        method,
        path,
        headers,
        body: body.to_string(),
    }
}

fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{pointer} in context.json"))
}

/// The suite case as our types: the auth, the options the case's `sign_body` asks for,
/// the request (its `Host` field becomes the URL's host, as it is when a user sends one)
/// and the signing time.
fn build(case: &SuiteCase) -> (AwsSigV4Auth, SigningOptions, ResolvedRequest, SystemTime) {
    let context: Value = serde_json::from_str(case.context).expect("context.json");
    assert_eq!(text(&context, "/timestamp"), SUITE_TIMESTAMP);
    assert_eq!(context["normalize"], Value::Bool(true));
    let auth = AwsSigV4Auth {
        access_key: text(&context, "/credentials/access_key_id").to_string(),
        secret_key: text(&context, "/credentials/secret_access_key").to_string(),
        session_token: context
            .pointer("/credentials/token")
            .and_then(Value::as_str)
            .map(str::to_string),
        region: text(&context, "/region").to_string(),
        service: text(&context, "/service").to_string(),
        ..AwsSigV4Auth::default()
    };
    let options = SigningOptions {
        unsigned_payload: false,
        content_sha256_header: context["sign_body"] == Value::Bool(true),
    };

    let parsed = parse_request(case.request);
    let host = parsed
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.clone())
        .expect("Host field");
    let headers = parsed
        .headers
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("host"))
        .map(|(name, value)| Header::new(name.clone(), value.clone()))
        .collect();
    let body = if parsed.body.is_empty() {
        RequestBody::None
    } else {
        RequestBody::Bytes(parsed.body.into_bytes())
    };
    let request = ResolvedRequest::new(
        Method::from_token(&parsed.method).expect("method"),
        &format!("https://{host}{}", parsed.path),
        headers,
        body,
        SendSettings::default(),
    )
    .expect("suite URL");
    let now = UNIX_EPOCH + Duration::from_secs(SUITE_UNIX_SECONDS);
    (auth, options, request, now)
}

/// Header fields as a sorted list of (lower-case name, value): the suite's signed request
/// fixes the fields, not their order.
fn normalized(headers: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = headers
        .into_iter()
        .map(|(name, value)| (name.to_ascii_lowercase(), value))
        .collect();
    headers.sort();
    headers
}

/// The `SignedHeaders=` list of the expected canonical request: the line after its blank
/// line.
fn expected_signed_headers(canonical_request: &str) -> &str {
    let lines: Vec<&str> = canonical_request.lines().collect();
    let blank = lines
        .iter()
        .rposition(|line| line.is_empty())
        .expect("blank line before the signed headers");
    lines.get(blank + 1).expect("signed headers line")
}

/// Sign the case and assert the request carries exactly the suite's signed header fields
/// (its `Host`, which our request leaves to the URL, aside).
fn assert_matches_suite(case: &SuiteCase) -> (ResolvedRequest, super::SigV4Signature) {
    let (auth, options, mut request, now) = build(case);
    let signed = sign(&auth, &mut request, now, options).expect("the suite case signs");

    let expected_fields = parse_request(case.signed_request)
        .headers
        .into_iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("host"));
    let actual_fields = request
        .headers
        .iter()
        .map(|header| (header.name.clone(), header.value.clone()));
    assert_eq!(normalized(actual_fields), normalized(expected_fields));

    let authorization = request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case("authorization"))
        .map(|header| header.value.as_str())
        .expect("Authorization field");
    assert!(
        authorization.contains(&format!(
            "SignedHeaders={},",
            expected_signed_headers(case.canonical_request)
        )),
        "signed headers match the suite's canonical request"
    );
    assert_eq!(signed.authorization, authorization);
    assert!(authorization.ends_with(&format!("Signature={}", signed.signature)));
    (request, signed)
}

#[test]
fn get_vanilla_matches_aws_suite() {
    let case = suite_case!("get-vanilla");
    let (request, _) = assert_matches_suite(&case);
    assert!(
        request
            .headers
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case("x-amz-date")
                && header.value == "20150830T123600Z")
    );
}

#[test]
fn post_with_body_matches_aws_suite() {
    let case = suite_case!("post-x-www-form-urlencoded");
    let (request, _) = assert_matches_suite(&case);
    assert_eq!(request.body, RequestBody::Bytes(b"Param1=value1".to_vec()));
}

#[test]
fn session_token_adds_security_token_header() {
    let case = suite_case!("get-vanilla-with-session-token");
    let (auth, _, _, _) = build(&case);
    let token = auth.session_token.clone().expect("the case has a token");
    let (request, signed) = assert_matches_suite(&case);

    let token_fields: Vec<&Header> = request
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("x-amz-security-token"))
        .collect();
    assert_eq!(token_fields.len(), 1);
    assert_eq!(
        token_fields.first().map(|header| &header.value),
        Some(&token)
    );

    // The token went on the wire, so whoever records the send must mask it like the
    // signature itself; and `Debug` shows none of them.
    let secrets = signed.secret_values();
    assert!(secrets.contains(&token.as_str()));
    assert!(secrets.contains(&signed.authorization.as_str()));
    assert!(secrets.contains(&signed.signature.as_str()));
    let debug = format!("{signed:?} {request:?}");
    for secret in [
        token.as_str(),
        signed.signature.as_str(),
        auth.secret_key.as_str(),
    ] {
        assert!(!debug.contains(secret), "Debug output leaks a credential");
    }
}
