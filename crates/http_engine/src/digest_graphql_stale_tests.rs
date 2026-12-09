//! Digest answers outside the plain REST send: a GraphQL request's challenge is answered
//! with the very bytes it sent first, and a `stale=true` 401 to the answer goes back to
//! the user rather than starting another round. Fixture credentials are obviously fake
//! (`.agents/rules/tests.md`).

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, Body, DigestAlgorithm, DigestAuth, GraphQlRequest, ItemId, Method};
use gpui::{AppContext, TestAppContext};
use secrets::MemorySecretStore;
use variables::ScopeStack;

use crate::digest::digest_test_support::{
    PASSWORD, RFC_SHA256_CHALLENGE, ScriptedTransport, authorization, digest_request, parameter,
    response, send_input,
};
use crate::graphql::GraphQlSendInput;
use crate::{AppliedAuth, HttpClient, RequestBody, SendOwner};

/// The RFC's SHA-256 challenge again, now saying the nonce answered was stale, with a
/// fresh nonce.
const STALE_CHALLENGE: &str = r#"Digest realm="http-auth@example.org", qop="auth", algorithm=SHA-256, nonce="nonce-example-fresh-0003", opaque="FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS", stale=true"#;

fn graphql_input() -> GraphQlSendInput {
    GraphQlSendInput {
        request: GraphQlRequest {
            id: ItemId::new(),
            name: "digest graphql".to_string(),
            url: "https://example.test/dir/index.html?page=1".to_string(),
            headers: Vec::new(),
            auth: Auth::Digest(DigestAuth {
                username: "digest-user-example".to_string(),
                password: PASSWORD.to_string(),
                algorithm: DigestAlgorithm::Sha256,
                ..DigestAuth::default()
            }),
            query: "query Items($n: Int) { items(first: $n) { id } }".to_string(),
            variables: "{\"n\": 2}".to_string(),
            operation_name: Some("Items".to_string()),
            settings: None,
            extra: BTreeMap::new(),
        },
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_, _| None),
    }
}

#[gpui::test]
async fn a_graphql_digest_answer_resends_the_identical_body_bytes(cx: &mut TestAppContext) {
    let transport = ScriptedTransport::new([
        response(401, &[RFC_SHA256_CHALLENGE], ""),
        response(200, &[], r#"{"data":{"items":[]}}"#),
    ]);
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));

    let outcome = client
        .update(cx, |client, cx| {
            client.send_graphql(SendOwner::Shared, graphql_input(), None, cx)
        })
        .expect("the GraphQL request builds")
        .await
        .expect("the send completes");

    let requests = transport.requests();
    assert_eq!(requests.len(), 2, "the challenge is answered once");
    assert_eq!(authorization(&requests[0]), None);
    assert!(
        authorization(&requests[1]).is_some_and(|answer| answer.starts_with("Digest ")),
        "the resend carries the Digest answer"
    );
    let RequestBody::Bytes(first) = &requests[0].body else {
        panic!("a GraphQL body is bytes: {:?}", requests[0].body);
    };
    assert!(
        String::from_utf8_lossy(first).contains("items(first: $n)"),
        "the encoded GraphQL document went out"
    );
    assert_eq!(requests[0].body, requests[1].body, "the same bytes again");
    assert_eq!(requests[0].method, requests[1].method);
    assert_eq!(outcome.auth, AppliedAuth::Applied);
    assert_eq!(outcome.response.status, 200);
}

#[gpui::test]
async fn a_stale_second_401_is_returned_without_a_third_request(cx: &mut TestAppContext) {
    let transport = ScriptedTransport::new([
        response(401, &[RFC_SHA256_CHALLENGE], "first"),
        response(401, &[STALE_CHALLENGE], "stale"),
        response(200, &[], "never asked for"),
    ]);
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let request = digest_request(Method::Get, DigestAlgorithm::Sha256, Body::None);

    let outcome = client
        .update(cx, |client, cx| {
            client.send_request(send_input(request), cx)
        })
        .await
        .expect("the send completes");

    let requests = transport.requests();
    assert_eq!(
        requests.len(),
        2,
        "the stale nonce is not answered again: one request, one answer"
    );
    let answer = authorization(&requests[1]).expect("the answer carries Authorization");
    assert_eq!(
        parameter(answer, "nonce").as_deref(),
        Some("7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v"),
        "the answer used the first challenge's nonce"
    );
    assert_eq!(
        outcome.response.status, 401,
        "the stale 401 reaches the user"
    );
    assert!(
        outcome
            .response
            .headers
            .iter()
            .any(|header| header.value.contains("stale=true")),
        "the user sees the stale challenge that came back"
    );
}
