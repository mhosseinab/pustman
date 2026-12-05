//! OAuth 1.0 signs the request as sent: with the auto Content-Type disabled, a
//! url-encoded body does not go out as a form, so body placement falls back to the query
//! and the body's fields are not signed as form parameters (RFC 5849 §3.4.1.3.1).

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{
    Auth, Body, HttpRequest, ItemId, KeyValue, Method, OAuth1Auth, OAuth1Placement, RequestSettings,
};
use gpui::{AppContext, TestAppContext};
use secrets::{MemorySecretStore, SecretKey};
use variables::{ScopeKind, ScopeStack};

use crate::request::RequestBody;
use crate::{FakeTransport, HttpClient, SendInput};

#[gpui::test]
async fn oauth1_body_placement_falls_back_to_query_when_auto_content_type_is_disabled(
    cx: &mut TestAppContext,
) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "ok");
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let mut request = form_request();
    request.settings = Some(RequestSettings {
        disabled_auto_headers: vec![String::from("Content-Type")],
        ..RequestSettings::default()
    });

    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request), cx)
        })
        .await
        .unwrap();

    let sent = transport.requests();
    assert_eq!(sent.len(), 1, "the send reached the transport once");
    let sent = &sent[0];
    assert!(
        sent.auto_headers
            .iter()
            .all(|header| !header.name.eq_ignore_ascii_case("content-type")),
        "the disabled Content-Type is not sent"
    );
    let RequestBody::Bytes(body) = &sent.body else {
        panic!("the url-encoded body is sent as bytes");
    };
    assert_eq!(
        body.as_slice(),
        b"a=1",
        "the oauth_* parameters are not put in a body that is not sent as a form"
    );
    let query: Vec<(String, String)> = sent
        .url
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    assert!(
        query.iter().any(|(name, _)| name == "oauth_signature"),
        "the signature falls back to the query: {:?}",
        query.iter().map(|(name, _)| name).collect::<Vec<_>>()
    );
    assert!(
        query.iter().all(|(name, _)| name != "a"),
        "the body field is not moved into the query"
    );
}

/// A POST with a url-encoded body `a=1` and OAuth 1.0 asking for body placement.
fn form_request() -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "oauth1 disabled content-type test".to_string(),
        method: Method::Post,
        url: "https://example.test/resource".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::UrlEncoded {
            fields: vec![KeyValue {
                key: "a".to_string(),
                value: Some("1".to_string()),
                description: None,
                enabled: true,
                extra: BTreeMap::new(),
            }],
            extra: BTreeMap::new(),
        },
        auth: Auth::OAuth1(OAuth1Auth {
            consumer_key: "consumer-key-example".to_string(),
            consumer_secret: "consumer-secret-REDACTED-example".to_string(),
            nonce: Some("fixed-nonce".to_string()),
            timestamp: Some("1700000000".to_string()),
            add_to: OAuth1Placement::Body,
            ..OAuth1Auth::default()
        }),
        settings: None,
        examples: Vec::new(),
        extra: Default::default(),
    }
}

fn send_input(request: HttpRequest) -> SendInput {
    SendInput {
        request,
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(lookup),
    }
}

/// No name is bound to a keychain entry: this test sends no secret.
fn lookup(_kind: ScopeKind, _name: &str) -> Option<SecretKey> {
    None
}
