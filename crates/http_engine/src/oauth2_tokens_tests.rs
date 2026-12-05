//! OAuth 2.0 tokens: stored only in the keychain, sent from there, refreshed before
//! a send when about to expire, and a send with no token stops with an actionable error.

use std::sync::Arc;
use std::time::Duration;

use api_model::Method;
use gpui::TestAppContext;
use secrets::{MemorySecretStore, SecretStore};

use super::OAuthTokenMissing;
use crate::oauth2_tokens_test_support::{
    ACCESS_TOKEN, API_URL, REFRESH_TOKEN, REFRESHED_TOKEN, TOKEN_URL, authorization, body_text,
    client, key_of, oauth2_request, send_input, store_tokens, token_reply, token_set,
};
use crate::{FakeTransport, PipelineError};

#[gpui::test]
async fn token_saved_only_in_secret_store(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let tokens = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::hours(1)),
        Some(REFRESH_TOKEN),
    );
    store_tokens(cx, &client, &secrets, &request, &tokens);

    // The keychain entry holds both tokens.
    let stored = secrets.get(&key_of(&request)).expect("a keychain entry");
    assert!(stored.expose().contains(ACCESS_TOKEN));
    assert!(stored.expose().contains(REFRESH_TOKEN));

    // Outside the keychain: the token type and expiry, and no token material.
    let registry = client.read_with(cx, |client, _| client.oauth2_tokens());
    let status = registry.status(&key_of(&request)).expect("a status");
    assert_eq!(status.token_type, "Bearer");
    assert_eq!(status.expires_at, tokens.expires_at);
    for shown in [
        format!("{status:?}"),
        format!("{registry:?}"),
        format!("{tokens:?}"),
        serde_json::to_string(&request).expect("the request serializes"),
    ] {
        assert!(!shown.contains(ACCESS_TOKEN), "{shown}");
        assert!(!shown.contains(REFRESH_TOKEN), "{shown}");
    }

    // The send reads it from the keychain.
    let outcome = client
        .update(cx, |client, cx| {
            client.send_request(send_input(request.clone(), &secrets), cx)
        })
        .await
        .expect("the send completes");
    let requests = transport.requests();
    assert_eq!(requests.len(), 1, "no token request: the token is fresh");
    let expected = format!("Bearer {ACCESS_TOKEN}");
    assert_eq!(authorization(&requests[0]), Some(expected.as_str()));
    assert_eq!(outcome.auth, crate::AppliedAuth::Applied);
}

#[gpui::test]
async fn expired_token_refreshed_before_send(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport
        .push_response(Duration::ZERO, 200, token_reply(REFRESHED_TOKEN))
        .push_response(Duration::ZERO, 200, "{}");
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    // Expiring inside the 30 s margin counts as expired.
    let tokens = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::seconds(10)),
        Some(REFRESH_TOKEN),
    );
    store_tokens(cx, &client, &secrets, &request, &tokens);

    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request.clone(), &secrets), cx)
        })
        .await
        .expect("the send completes");

    let requests = transport.requests();
    assert_eq!(requests.len(), 2, "one refresh, then the send");
    assert_eq!(requests[0].method, Method::Post);
    assert_eq!(requests[0].url.as_str(), TOKEN_URL);
    let form = body_text(&requests[0]);
    assert!(form.contains("grant_type=refresh_token"), "{form}");
    assert!(form.contains(REFRESH_TOKEN), "{form}");
    assert_eq!(requests[1].url.as_str(), API_URL);
    let expected = format!("Bearer {REFRESHED_TOKEN}");
    assert_eq!(authorization(&requests[1]), Some(expected.as_str()));

    // The refreshed set replaced the old one in the keychain, keeping the refresh token
    // the server did not rotate.
    let stored = secrets.get(&key_of(&request)).expect("a keychain entry");
    assert!(stored.expose().contains(REFRESHED_TOKEN));
    assert!(!stored.expose().contains(ACCESS_TOKEN));
    assert!(stored.expose().contains(REFRESH_TOKEN));
}

#[gpui::test]
async fn missing_token_fails_with_actionable_error(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());

    let result = client
        .update(cx, |client, cx| {
            client.send_request(send_input(oauth2_request(), &secrets), cx)
        })
        .await;

    let Err(PipelineError::OAuthTokenMissing { reason }) = result else {
        panic!("the send stops for want of a token: {result:?}");
    };
    assert_eq!(reason, OAuthTokenMissing::NoToken);
    assert!(transport.requests().is_empty(), "nothing went on the wire");
    assert!(reason.user_message().contains("no stored OAuth 2.0 token"));
    assert!(
        reason
            .suggested_fix()
            .contains("Get an OAuth 2.0 access token")
    );
}
