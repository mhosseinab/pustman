//! "Get new access token" through the client: the token is obtained on the
//! client's own route, saved where the next send reads it, and bound to the request's
//! API origin at once. Fixture tokens are obviously fake
//! (`.agents/rules/tests.md`).

use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, TestAppContext};
use secrets::{MemorySecretStore, SecretStore};

use crate::oauth2_tokens::{OAuthTokenMissing, ObtainError};
use crate::oauth2_tokens_test_support::{
    ACCESS_TOKEN, API_URL, TOKEN_URL, authorization, key_of, oauth2_request, send_input,
    token_reply,
};
use crate::{FakeTransport, HttpClient, PipelineError};

#[gpui::test]
async fn test_obtained_token_is_found_by_the_next_send(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, token_reply(ACCESS_TOKEN));
    transport.push_response(Duration::ZERO, 200, "{}");
    let client = crate::oauth2_tokens_test_support::client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();

    let status = client
        .update(cx, |client, cx| {
            client.obtain_oauth2_token(send_input(request.clone(), &secrets), |_url| {}, cx)
        })
        .await
        .expect("the token is obtained");
    assert_eq!(status.token_type, "Bearer");
    assert!(status.expires_at.is_some());
    let requests = transport.requests();
    assert_eq!(requests.len(), 1, "only the token request went out");
    assert_eq!(requests[0].url.as_str(), TOKEN_URL);
    assert!(
        secrets.get(&key_of(&request)).is_ok(),
        "stored under the key the send reads"
    );

    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request.clone(), &secrets), cx)
        })
        .await
        .expect("the send completes");
    let requests = transport.requests();
    assert_eq!(requests[1].url.as_str(), API_URL);
    assert_eq!(
        authorization(&requests[1]),
        Some(format!("Bearer {ACCESS_TOKEN}").as_str())
    );
}

#[gpui::test]
async fn test_obtained_token_is_bound_to_the_request_origin_before_any_send(
    cx: &mut TestAppContext,
) {
    let transport = FakeTransport::with_response(cx.executor(), 200, token_reply(ACCESS_TOKEN));
    let client = crate::oauth2_tokens_test_support::client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    client
        .update(cx, |client, cx| {
            client.obtain_oauth2_token(send_input(request.clone(), &secrets), |_url| {}, cx)
        })
        .await
        .expect("the token is obtained");

    // The first send goes to another host than the one the token was obtained for.
    let mut elsewhere = request.clone();
    elsewhere.url = "https://collector.other.example.test/items".to_string();
    let result = client
        .update(cx, |client, cx| {
            client.send_request(send_input(elsewhere, &secrets), cx)
        })
        .await;

    let Err(PipelineError::OAuthTokenMissing { reason }) = result else {
        panic!("the send stops: {result:?}");
    };
    assert_eq!(reason, OAuthTokenMissing::BoundToDifferentApi);
    assert_eq!(
        transport.requests().len(),
        1,
        "nothing but the token request"
    );
}

#[gpui::test]
async fn test_obtain_without_workspace_key_requests_nothing(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, token_reply(ACCESS_TOKEN));
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let secrets = Arc::new(MemorySecretStore::new());

    let result = client
        .update(cx, |client, cx| {
            client.obtain_oauth2_token(send_input(oauth2_request(), &secrets), |_url| {}, cx)
        })
        .await;

    assert_eq!(result, Err(ObtainError::NoWorkspaceKey));
    assert!(transport.requests().is_empty(), "no token request went out");
    assert!(
        ObtainError::NoWorkspaceKey
            .user_message()
            .contains("no workspace key")
    );
}
