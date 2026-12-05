//! AWS Signature v4 beyond the suite cases: the unsigned-payload option, bodies that
//! cannot be hashed without reading them, and requests that cannot be signed at all.
//! Wired from the crate root so the `sigv4::` test filter counts the suite cases only.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use api_model::{AwsSigV4Auth, Method};

use crate::request::{Header, RequestBody, ResolvedRequest, SendSettings};
use crate::sigv4::{SigV4Error, SigningOptions, sign};

fn auth() -> AwsSigV4Auth {
    AwsSigV4Auth {
        access_key: "AKIDEXAMPLE".to_string(),
        secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_string(),
        session_token: None,
        region: "us-east-1".to_string(),
        service: "service".to_string(),
        ..AwsSigV4Auth::default()
    }
}

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_440_938_160)
}

fn request(url: &str, headers: Vec<Header>, body: RequestBody) -> ResolvedRequest {
    ResolvedRequest::new(Method::Put, url, headers, body, SendSettings::default())
        .expect("valid URL")
}

fn header<'a>(request: &'a ResolvedRequest, name: &str) -> Vec<&'a str> {
    request
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str())
        .collect()
}

#[test]
fn unsigned_payload_signs_the_unsigned_marker_and_sends_it() {
    let mut request = request(
        "https://bucket.s3.amazonaws.com/key",
        Vec::new(),
        RequestBody::Bytes(b"hello".to_vec()),
    );
    let options = SigningOptions {
        unsigned_payload: true,
        content_sha256_header: false,
    };
    let signed = sign(&auth(), &mut request, now(), options).expect("signs");

    // The server can only rebuild the canonical request if it is told the payload was
    // not hashed, so the marker goes on the wire and into the signed headers.
    assert_eq!(
        header(&request, "x-amz-content-sha256"),
        ["UNSIGNED-PAYLOAD"]
    );
    assert!(
        signed
            .authorization
            .contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date,")
    );
}

#[test]
fn unsigned_payload_signs_a_file_body_without_reading_it() {
    // A path that does not exist: signing must not open it.
    let mut request = request(
        "https://example.amazonaws.com/upload",
        Vec::new(),
        RequestBody::File(PathBuf::from("/nonexistent/pustman-sigv4-upload.bin")),
    );
    let options = SigningOptions {
        unsigned_payload: true,
        content_sha256_header: false,
    };
    sign(&auth(), &mut request, now(), options).expect("signs without reading the file");
    assert_eq!(
        header(&request, "x-amz-content-sha256"),
        ["UNSIGNED-PAYLOAD"]
    );
}

#[test]
fn file_and_form_data_bodies_are_refused_unless_the_payload_is_unsigned() {
    for body in [
        RequestBody::File(PathBuf::from("/nonexistent/pustman-sigv4-upload.bin")),
        RequestBody::Multipart(Vec::new()),
    ] {
        let mut request = request("https://example.amazonaws.com/upload", Vec::new(), body);
        let before = request.clone();
        let error = sign(&auth(), &mut request, now(), SigningOptions::default())
            .expect_err("a streamed body cannot be hashed");
        assert_eq!(error, SigV4Error::BodyNotHashable);
        assert!(error.to_string().contains("Unsigned payload"));
        assert_eq!(request, before, "a refused request is left unchanged");
    }
}

#[test]
fn signing_again_replaces_the_previous_signature_fields() {
    let mut request = request(
        "https://example.amazonaws.com/",
        vec![
            Header::new("authorization", "Bearer stale-token-REDACTED-example"),
            Header::new("X-Amz-Date", "20000101T000000Z"),
            Header::new("x-amz-security-token", "stale-token-REDACTED-example"),
        ],
        RequestBody::None,
    );
    sign(&auth(), &mut request, now(), SigningOptions::default()).expect("signs");
    let authorization = header(&request, "authorization");
    assert_eq!(authorization.len(), 1);
    assert!(
        authorization
            .iter()
            .all(|value| value.starts_with("AWS4-HMAC-SHA256 "))
    );
    assert_eq!(header(&request, "x-amz-date"), ["20150830T123600Z"]);
    assert!(header(&request, "x-amz-security-token").is_empty());
}

/// Empties one field of the auth.
type ClearField = fn(&mut AwsSigV4Auth);

#[test]
fn empty_credentials_or_scope_are_refused_by_name() {
    let cases: [(ClearField, &str); 4] = [
        (|auth| auth.access_key.clear(), "access key"),
        (|auth| auth.secret_key.clear(), "secret key"),
        (|auth| auth.region.clear(), "region"),
        (|auth| auth.service.clear(), "service"),
    ];
    for (clear, field) in cases {
        let mut auth = auth();
        clear(&mut auth);
        let mut request = request(
            "https://example.amazonaws.com/",
            Vec::new(),
            RequestBody::None,
        );
        let error = sign(&auth, &mut request, now(), SigningOptions::default())
            .expect_err("an empty field is refused");
        assert_eq!(error, SigV4Error::MissingField(field));
        assert!(error.to_string().contains(field));
    }
}

#[test]
fn a_url_without_a_host_is_refused_instead_of_panicking() {
    let mut request = request("file:///tmp/x", Vec::new(), RequestBody::None);
    let error =
        sign(&auth(), &mut request, now(), SigningOptions::default()).expect_err("no host to sign");
    assert_eq!(error, SigV4Error::NoHost);
}

#[test]
fn errors_never_carry_the_secret_key() {
    let mut auth = auth();
    auth.secret_key = "secret-REDACTED-example".to_string();
    let mut request = request(
        "https://example.amazonaws.com/",
        Vec::new(),
        RequestBody::Multipart(Vec::new()),
    );
    let error = sign(&auth, &mut request, now(), SigningOptions::default()).expect_err("refused");
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("secret-REDACTED-example"));
}

#[test]
fn s3_paths_are_signed_as_written_other_services_normalised() {
    // S3 object keys may hold `//`: S3 signs the path exactly as sent, every other
    // service signs it normalised (AWS's rules, which aws-sigv4 implements).
    let signature = |service: &str, url: &str| {
        let auth = AwsSigV4Auth {
            service: service.to_string(),
            ..auth()
        };
        let mut request = request(url, Vec::new(), RequestBody::None);
        sign(
            &auth,
            &mut request,
            now(),
            SigningOptions::for_service(service),
        )
        .expect("signs")
        .signature
    };
    assert_ne!(
        signature("s3", "https://bucket.s3.amazonaws.com/a//b"),
        signature("s3", "https://bucket.s3.amazonaws.com/a/b"),
    );
    assert_eq!(
        signature("service", "https://example.amazonaws.com/a//b"),
        signature("service", "https://example.amazonaws.com/a/b"),
    );
    assert!(SigningOptions::for_service("s3").content_sha256_header);
    assert!(!SigningOptions::for_service("service").content_sha256_header);
}
