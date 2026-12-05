//! OAuth 1.0 with its parameters in the request body:
//! the signature, both secrets and the token leave no form of themselves — raw,
//! percent-encoded, PLAINTEXT's double encoding, form-encoded — in the stored Console
//! entry or a HAR export. The transport echoes the request's body back, as a server
//! that reflects its input does.
//!
//! Fixture values are obviously fake (`.agents/rules/tests.md`).

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{
    Auth, Body, HttpRequest, ItemId, KeyValue, Method, OAuth1Auth, OAuth1Placement,
    OAuth1SignatureMethod,
};
use console::har::export_har;
use console::{ConsoleEntry, ConsoleStore, record_outcome};
use futures::FutureExt;
use futures::future::BoxFuture;
use gpui::{AppContext, TestAppContext};
use http_engine::oauth1::encode;
use http_engine::{
    Header, HttpClient, RequestBody, ResolvedRequest, Response, ResponseBody, SendInput, Transport,
    TransportError,
};
use secrets::{MemorySecretStore, SecretKey};
use variables::{ScopeKind, ScopeStack};

const CONSUMER_SECRET: &str = "consumer+REDACTED/secret=";
const TOKEN_SECRET: &str = "token+REDACTED/secret=";
const TOKEN: &str = "access+REDACTED/token=";

#[gpui::test]
async fn a_body_placed_hmac_signature_leaves_no_secret_in_the_console_or_har(
    cx: &mut TestAppContext,
) {
    send_and_check(cx, OAuth1SignatureMethod::HmacSha1).await;
}

#[gpui::test]
async fn a_body_placed_plaintext_signature_leaves_no_secret_in_the_console_or_har(
    cx: &mut TestAppContext,
) {
    send_and_check(cx, OAuth1SignatureMethod::Plaintext).await;
}

async fn send_and_check(cx: &mut TestAppContext, method: OAuth1SignatureMethod) {
    let sent = Arc::new(Mutex::new(None));
    let client = cx.new(|_| HttpClient::new(Arc::new(EchoTransport { sent: sent.clone() })));
    let input = SendInput {
        request: request(method),
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(no_secrets),
    };
    let outcome = client
        .update(cx, |client, cx| client.send_request(input, cx))
        .await
        .expect("the send succeeds");
    cx.run_until_parked();

    let body = match sent.lock().expect("the lock is free").take() {
        Some(RequestBody::Bytes(bytes)) => String::from_utf8(bytes).expect("a form body"),
        _ => panic!("the request went out with a byte body"),
    };
    let params: BTreeMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    let signature = params
        .get("oauth_signature")
        .expect("the signature is in the body")
        .clone();
    assert_eq!(params.get("oauth_token").map(String::as_str), Some(TOKEN));

    let entries = cx.update(|cx| {
        let init = settings::SettingsStore::init(cx, None);
        assert_eq!(init, Ok(()), "the store starts from the bundled defaults");
        console::init(cx);
        record_outcome(&outcome, cx);
        cx.global::<ConsoleStore>()
            .entries()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    });
    assert_eq!(entries.len(), 1, "the send lands exactly one Console entry");
    let har = export_har(&entries, &outcome.secrets_used, false);
    assert_eq!(har.warning, None, "every secret could be masked");

    for value in [signature.as_str(), CONSUMER_SECRET, TOKEN_SECRET, TOKEN] {
        for (what, form) in forms_of(value) {
            assert_absent(&entries, &har.json, &what, &form);
        }
    }
}

fn assert_absent(entries: &[ConsoleEntry], har: &str, what: &str, form: &str) {
    for entry in entries {
        for (field, text) in [
            ("url", entry.url.as_str()),
            ("raw_request", entry.raw_request.as_str()),
            ("raw_response", entry.raw_response.as_str()),
        ] {
            assert!(
                !text.contains(form),
                "the Console entry's {field} leaked {what}"
            );
        }
    }
    assert!(!har.contains(form), "the HAR export leaked {what}");
}

/// The raw value, its RFC 5849 encoding, that encoding encoded again (PLAINTEXT in a
/// body), and its form encoding.
fn forms_of(value: &str) -> Vec<(String, String)> {
    let encoded = encode(value);
    vec![
        (format!("the raw value of {value:?}"), value.to_string()),
        (format!("the encoded {value:?}"), encoded.clone()),
        (format!("the double-encoded {value:?}"), encode(&encoded)),
        (
            format!("the form-encoded {value:?}"),
            url::form_urlencoded::byte_serialize(value.as_bytes()).collect(),
        ),
    ]
}

/// Echoes the request body back and keeps it for the test.
struct EchoTransport {
    sent: Arc<Mutex<Option<RequestBody>>>,
}

impl Transport for EchoTransport {
    fn send(
        &self,
        request: ResolvedRequest,
    ) -> BoxFuture<'static, Result<Response, TransportError>> {
        let body = match &request.body {
            RequestBody::Bytes(bytes) => bytes.clone(),
            _ => Vec::new(),
        };
        if let Ok(mut sent) = self.sent.lock() {
            *sent = Some(request.body.clone());
        }
        async move {
            let mut response = Response::new(200, "OK", ResponseBody::Bytes(body));
            response.headers = vec![Header::new(
                "Content-Type",
                "application/x-www-form-urlencoded",
            )];
            Ok(response)
        }
        .boxed()
    }
}

fn request(method: OAuth1SignatureMethod) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "OAuth 1.0 in the body".to_string(),
        method: Method::Post,
        url: "https://api.example.test/statuses".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::UrlEncoded {
            fields: vec![KeyValue {
                key: "status".to_string(),
                value: Some("hello".to_string()),
                description: None,
                enabled: true,
                extra: BTreeMap::new(),
            }],
            extra: BTreeMap::new(),
        },
        auth: Auth::OAuth1(OAuth1Auth {
            consumer_key: "consumer-key-example".to_string(),
            consumer_secret: CONSUMER_SECRET.to_string(),
            token: TOKEN.to_string(),
            token_secret: TOKEN_SECRET.to_string(),
            signature_method: method.as_str().to_string(),
            add_to: OAuth1Placement::Body,
            ..OAuth1Auth::default()
        }),
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn no_secrets(_kind: ScopeKind, _name: &str) -> Option<SecretKey> {
    None
}
