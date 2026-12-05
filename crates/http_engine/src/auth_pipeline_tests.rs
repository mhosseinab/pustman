//! Sending with AWS SigV4 and JWT Bearer auth: the credential is applied after
//! `{{variables}}` resolve and before the request leaves, and History and the Console keep
//! the auth kind without any of its secrets. Fixture credentials are obviously fake
//! (`.agents/rules/tests.md`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use api_model::{
    ApiKeyLocation, Auth, AwsSigV4Auth, Body, HttpRequest, ItemId, JwtAlgorithm, JwtBearerAuth,
    Method, RawLanguage, Variable, VariableKind, redact_headers, redact_text, redact_url,
};
use futures::FutureExt;
use futures::future::BoxFuture;
use gpui::{AppContext, TestAppContext};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::{HistoryEntry, LocalStore};
use time::{Date, Month, PrimitiveDateTime, Time};
use variables::{ScopeKind, ScopeStack};

use crate::sigv4::{self, SigningOptions};
use crate::{
    AppliedAuth, FakeTransport, Header, HistoryRecorder, HttpClient, RequestBody, ResolvedRequest,
    Response, ResponseBody, SendInput, SendOutcome, Transport, TransportError, jwt,
};

const WORKSPACE: &str = "workspace-under-test";
const AWS_SECRET: &str = "token-REDACTED-aws-secret-key";
const AWS_SESSION: &str = "token-REDACTED-aws-session-token";
const JWT_SECRET: &str = "token-REDACTED-jwt-shared-secret";

fn request_with(auth: Auth, method: Method, body: Body) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "signed".to_string(),
        method,
        url: "https://api.example.test/items?b=2&a=1".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body,
        auth,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn json_body(text: &str) -> Body {
    Body::Raw {
        language: RawLanguage::Json,
        text: text.to_string(),
        extra: BTreeMap::new(),
    }
}

/// AWS SigV4 whose secret key, session token and region come from `{{variables}}`.
fn sigv4_auth() -> AwsSigV4Auth {
    AwsSigV4Auth {
        access_key: "AKIDEXAMPLE".to_string(),
        secret_key: "{{aws_secret}}".to_string(),
        session_token: Some("{{aws_session}}".to_string()),
        region: "{{aws_region}}".to_string(),
        service: "execute-api".to_string(),
        ..AwsSigV4Auth::default()
    }
}

/// HS256 JWT Bearer with a `JWT` prefix, its secret and one claim from `{{variables}}`.
fn jwt_auth() -> JwtBearerAuth {
    JwtBearerAuth {
        algorithm: JwtAlgorithm::Hs256,
        secret_or_key: "{{jwt_secret}}".to_string(),
        payload: r#"{"sub":"{{user}}"}"#.to_string(),
        header_prefix: "JWT".to_string(),
        add_to: ApiKeyLocation::Header,
        ..JwtBearerAuth::default()
    }
}

fn variable(key: &str, value: &str, kind: VariableKind) -> Variable {
    Variable {
        key: key.to_string(),
        // A secret's value lives in the keychain, never in the variable.
        value: (kind == VariableKind::Default).then(|| value.to_string()),
        kind,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![
            variable("aws_secret", AWS_SECRET, VariableKind::Secret),
            variable("aws_session", AWS_SESSION, VariableKind::Secret),
            variable("aws_region", "eu-west-1", VariableKind::Default),
            variable("jwt_secret", JWT_SECRET, VariableKind::Secret),
            variable("user", "user-42", VariableKind::Default),
        ],
    );
    scopes
}

fn secret_key(_kind: ScopeKind, name: &str) -> Option<SecretKey> {
    SecretKey::new(WORKSPACE, "environment", name).ok()
}

/// The keychain holding the secret variables' values.
fn keychain() -> MemorySecretStore {
    let store = MemorySecretStore::new();
    for (name, value) in [
        ("aws_secret", AWS_SECRET),
        ("aws_session", AWS_SESSION),
        ("jwt_secret", JWT_SECRET),
    ] {
        let key = secret_key(ScopeKind::Environment, name).expect("a valid key");
        store
            .set(&key, &SecretValue::new(value))
            .expect("the fake keychain stores it");
    }
    store
}

fn send_input(request: HttpRequest) -> SendInput {
    SendInput {
        request,
        ancestors: Vec::new(),
        scopes: scopes(),
        secrets: Arc::new(keychain()),
        secret_key: Arc::new(secret_key),
    }
}

async fn send(
    cx: &mut TestAppContext,
    transport: Arc<dyn Transport>,
    request: HttpRequest,
    store: Option<Arc<Mutex<LocalStore>>>,
) -> SendOutcome {
    let client = cx.new(|_| HttpClient::new(transport));
    if let Some(store) = store {
        client.update(cx, |client, _| {
            client.set_history(HistoryRecorder::new(store, WORKSPACE));
        });
    }
    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request), cx)
        })
        .await
        .expect("the send completes")
}

fn header<'a>(request: &'a ResolvedRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str())
}

/// `X-Amz-Date`'s `YYYYMMDDTHHMMSSZ` as the instant it names.
fn amz_date(text: &str) -> SystemTime {
    let number = |range: std::ops::Range<usize>| -> u32 {
        text.get(range)
            .and_then(|digits| digits.parse().ok())
            .expect("X-Amz-Date is YYYYMMDDTHHMMSSZ")
    };
    let month = Month::try_from(u8::try_from(number(4..6)).expect("a month")).expect("a month");
    let date = Date::from_calendar_date(
        i32::try_from(number(0..4)).expect("a year"),
        month,
        u8::try_from(number(6..8)).expect("a day"),
    )
    .expect("a date");
    let time = Time::from_hms(
        u8::try_from(number(9..11)).expect("an hour"),
        u8::try_from(number(11..13)).expect("a minute"),
        u8::try_from(number(13..15)).expect("a second"),
    )
    .expect("a time");
    PrimitiveDateTime::new(date, time).assume_utc().into()
}

#[gpui::test]
async fn sigv4_request_leaves_signed(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "ok");
    let body = r#"{"name":"pustman"}"#;
    let request = request_with(Auth::AwsSigV4(sigv4_auth()), Method::Post, json_body(body));

    let outcome = send(cx, Arc::new(transport.clone()), request, None).await;

    assert_eq!(outcome.auth, AppliedAuth::Applied);
    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    let sent = &requests[0];
    assert_eq!(sent.body, RequestBody::Bytes(body.as_bytes().to_vec()));
    let authorization = header(sent, "authorization").expect("the request is signed");
    assert!(
        authorization.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"),
        "{authorization}"
    );
    assert!(
        authorization.contains("/eu-west-1/execute-api/aws4_request"),
        "the region resolved before signing: {authorization}"
    );
    assert_eq!(header(sent, "x-amz-security-token"), Some(AWS_SESSION));
    let date = header(sent, "x-amz-date").expect("the signing time is sent");

    // Signing the request exactly as it went out, at the time it names, gives the same
    // signature: it covers the sent method, URL, headers and body bytes, and nothing
    // changed them after signing.
    let mut resigned = sent.clone();
    let resolved_auth = AwsSigV4Auth {
        secret_key: AWS_SECRET.to_string(),
        session_token: Some(AWS_SESSION.to_string()),
        region: "eu-west-1".to_string(),
        ..sigv4_auth()
    };
    sigv4::sign(
        &resolved_auth,
        &mut resigned,
        amz_date(date),
        SigningOptions::for_service("execute-api"),
    )
    .expect("the sent request signs");
    assert_eq!(resigned.headers, sent.headers);
    assert!(
        !sent.settings.keep_authorization,
        "a signature never follows a redirect"
    );
}

#[gpui::test]
async fn jwt_header_prefix_applied(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "ok");
    let request = request_with(Auth::JwtBearer(jwt_auth()), Method::Get, Body::None);

    let outcome = send(cx, Arc::new(transport.clone()), request, None).await;

    assert_eq!(outcome.auth, AppliedAuth::Applied);
    // HS256 without `iat` is deterministic: the token for the resolved claims and secret.
    let expected = jwt::sign(&JwtBearerAuth {
        secret_or_key: JWT_SECRET.to_string(),
        payload: r#"{"sub":"user-42"}"#.to_string(),
        ..jwt_auth()
    })
    .expect("the expected token signs");
    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        header(&requests[0], "authorization"),
        Some(format!("JWT {expected}").as_str())
    );
}

#[gpui::test]
async fn auth_secrets_absent_from_history_and_console(cx: &mut TestAppContext) {
    let store = open_store();

    let sigv4 = send(
        cx,
        Arc::new(EchoTransport),
        request_with(
            Auth::AwsSigV4(sigv4_auth()),
            Method::Post,
            json_body(r#"{"a":1}"#),
        ),
        Some(store.clone()),
    )
    .await;
    let authorization = header(&sigv4.request, "authorization")
        .expect("signed")
        .to_string();
    let signature = authorization
        .rsplit("Signature=")
        .next()
        .expect("the Authorization names its signature")
        .to_string();
    assert_eq!(signature.len(), 64, "{signature}");

    let jwt = send(
        cx,
        Arc::new(EchoTransport),
        request_with(Auth::JwtBearer(jwt_auth()), Method::Get, Body::None),
        Some(store.clone()),
    )
    .await;
    let bearer = header(&jwt.request, "authorization")
        .expect("a token was sent")
        .to_string();
    let token = bearer
        .strip_prefix("JWT ")
        .expect("the JWT prefix")
        .to_string();

    let forbidden = [
        AWS_SECRET,
        AWS_SESSION,
        authorization.as_str(),
        signature.as_str(),
        JWT_SECRET,
        bearer.as_str(),
        token.as_str(),
    ];

    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 2, "one history row per send");
    let mut texts = Vec::new();
    for row in &rows {
        texts.push(row.target.clone());
        texts.push(row.request_json.to_string());
        texts.push(format!("{:?}", row.response_summary_json));
        texts.push(
            String::from_utf8_lossy(row.response_body_prefix.as_deref().unwrap_or(&[]))
                .into_owned(),
        );
    }
    let history = texts.join("\n");
    assert!(history.contains("echo"), "the echoed body is stored");
    assert!(history.contains("aws_sigv4"), "History names the kind");
    assert!(history.contains("jwt_bearer"), "History names the kind");

    // The Console shows the request as sent and the response, redacted with the send's
    // secrets, as `console` does.
    for outcome in [&sigv4, &jwt] {
        let headers: Vec<(String, String)> = outcome
            .request
            .headers
            .iter()
            .chain(outcome.response.headers.iter())
            .map(|header| (header.name.clone(), header.value.clone()))
            .collect();
        texts.push(format!(
            "{:?}",
            redact_headers(&headers, &outcome.secrets_used)
        ));
        texts.push(redact_url(
            outcome.request.url.as_str(),
            &outcome.secrets_used,
        ));
        texts.push(redact_text(
            &String::from_utf8_lossy(outcome.response.body.as_bytes()),
            &outcome.secrets_used,
        ));
        texts.push(format!("{outcome:?}"));
    }
    for text in &texts {
        for secret in forbidden {
            assert!(!text.contains(secret), "an auth secret leaked: {text}");
        }
    }
}

/// A server reflecting the request: every header value and the URL come back in the body
/// and in a response header.
struct EchoTransport;

impl Transport for EchoTransport {
    fn send(
        &self,
        request: ResolvedRequest,
    ) -> BoxFuture<'static, Result<Response, TransportError>> {
        let mut echoed: Vec<String> = request
            .headers
            .iter()
            .map(|header| header.value.clone())
            .collect();
        echoed.push(request.url.to_string());
        let echoed = echoed.join("\n");
        let mut response = Response::new(
            200,
            "",
            ResponseBody::Bytes(format!("echo\n{echoed}").into_bytes()),
        );
        response.headers = vec![Header::new("X-Echo", echoed)];
        async move { Ok(response) }.boxed()
    }
}

fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn stored_rows(store: &Mutex<LocalStore>) -> Vec<HistoryEntry> {
    store
        .lock()
        .expect("the lock is free")
        .history()
        .search(WORKSPACE, "")
        .expect("the rows list")
}
