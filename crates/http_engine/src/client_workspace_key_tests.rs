//! The OAuth 2.0 workspace key travels with each send and obtain: a token
//! is read and stored only under the key the send carries, never a client-wide one, so
//! two workspaces' requests with one id never share a token. These clients never call
//! the test-only `set_workspace_key`. Fixture tokens are obviously fake.

use std::sync::Arc;
use std::time::Duration;

use api_model::OAuth2Grant;
use gpui::{AppContext, TestAppContext};
use secrets::{MemorySecretStore, SecretStore};

use crate::oauth2_tokens::{OAuthTokenMissing, ObtainError, token_key};
use crate::oauth2_tokens_test_support::{
    ACCESS_TOKEN, auth_of, authorization, oauth2_request, send_input, token_reply, token_set,
};
use crate::{FakeTransport, HttpClient, PipelineError, SendOwner};

const WORKSPACE_A: &str = "workspace-a-under-test";
const WORKSPACE_B: &str = "workspace-b-under-test";

#[gpui::test]
async fn test_a_send_reads_the_token_of_the_workspace_it_carries_only(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let key_a =
        token_key(WORKSPACE_A, &request.id, &OAuth2Grant::ClientCredentials).expect("a valid key");
    let registry = client.read_with(cx, |client, _| client.oauth2_tokens());
    registry
        .save(
            secrets.as_ref(),
            &key_a,
            auth_of(&request),
            &token_set(ACCESS_TOKEN, Some(time::Duration::hours(1)), None),
        )
        .expect("the token is saved");

    for carried in [Some(WORKSPACE_B), None] {
        let input = send_input(request.clone(), &secrets);
        let send = client.update(cx, |client, cx| {
            client.send_request_recorded_in(
                SendOwner::Shared,
                input,
                carried.map(str::to_owned),
                cx,
            )
        });
        cx.run_until_parked();
        let result = send.await;
        assert!(
            matches!(
                result,
                Err(PipelineError::OAuthTokenMissing {
                    reason: OAuthTokenMissing::NoToken
                })
            ),
            "a send carrying {carried:?} finds no token, got {result:?}"
        );
        assert!(transport.requests().is_empty(), "nothing goes out");
    }

    let input = send_input(request.clone(), &secrets);
    let send = client.update(cx, |client, cx| {
        client.send_request_recorded_in(SendOwner::Shared, input, Some(WORKSPACE_A.into()), cx)
    });
    cx.run_until_parked();
    send.await.expect("workspace A's send goes out");
    let requests = transport.requests();
    let sent = requests.first().expect("one request went out");
    assert_eq!(
        authorization(sent),
        Some(format!("Bearer {ACCESS_TOKEN}").as_str())
    );
}

#[gpui::test]
async fn test_obtain_stores_under_the_workspace_it_carries_and_needs_one(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, token_reply(ACCESS_TOKEN));
    transport.push_response(Duration::ZERO, 200, "{}");
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let grant = OAuth2Grant::ClientCredentials;

    let input = send_input(request.clone(), &secrets);
    let obtain = client.update(cx, |client, cx| {
        client.obtain_oauth2_token_in(input, None, |_| {}, cx)
    });
    assert!(
        matches!(obtain.await, Err(ObtainError::NoWorkspaceKey)),
        "an obtain carrying no workspace key fails before any request"
    );
    assert!(transport.requests().is_empty());

    let input = send_input(request.clone(), &secrets);
    let obtain = client.update(cx, |client, cx| {
        client.obtain_oauth2_token_in(input, Some(WORKSPACE_A), |_| {}, cx)
    });
    cx.run_until_parked();
    obtain.await.expect("the token is obtained");
    let key_a = token_key(WORKSPACE_A, &request.id, &grant).expect("a valid key");
    let key_b = token_key(WORKSPACE_B, &request.id, &grant).expect("a valid key");
    assert!(secrets.get(&key_a).is_ok(), "stored under workspace A");
    assert!(secrets.get(&key_b).is_err(), "nothing under workspace B");
    client.read_with(cx, |client, _| {
        assert_eq!(
            client.oauth2_token_key_in(Some(WORKSPACE_A), &request.id, &grant),
            Some(key_a.clone())
        );
        assert_eq!(client.oauth2_token_key_in(None, &request.id, &grant), None);
        assert_eq!(client.oauth2_token_key(&request.id, &grant), None);
    });
}
