//! The exit criterion "OAuth 2.0 PKCE against a local test IdP" (PRD §11,
//! REQ-HTTP-07), end to end through the real code: `http_engine::oauth2_pkce::authorize`
//! opens the authorize URL in a fake system browser, its loopback listener receives the
//! provider's redirect, the exchange redeems the code with the PKCE verifier; the token
//! goes into the keychain through the client's own registry under the app's workspace
//! key (`pustman::scope_wiring::workspace_key` → `HttpClient::set_workspace_key` →
//! `oauth2_tokens::token_key`), and `HttpClient::send_request` puts it on a request to the
//! provider's protected endpoint over `ReqwestTransport`.
//!
//! The provider (`support/oauth_idp.rs`) issues a code only for the challenge and a
//! loopback redirect URI, and redeems it only with the matching verifier — the control
//! test below proves it refuses a wrong one, so the flow passing means the verifier was
//! right. The token-store bindings hold end to end: the stored token is refused for another
//! token-URL provider and for another API origin, and neither is contacted.
//!
//! Not covered here: the implicit grant's fragment poster checks the `Origin` of its POST
//!, which only a browser engine running the page's script can exercise — the
//! fake browser runs no script; `http_engine`'s `oauth2_pkce_edge_tests.rs` covers the
//! listener's refusal of a foreign `Origin` directly. The Auth tab's "Get token" button
//! is not wired yet, so this test composes the same public calls the
//! button will make.
//!
//! Fixture values are obviously fake (`.agents/rules/tests.md`).

#![allow(clippy::expect_used)]

// Shared with `oauth_redaction.rs`; each test binary uses a different part of it.
#[allow(dead_code)]
#[path = "support/oauth_idp.rs"]
mod oauth_idp;

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{
    Auth, Body, ClientAuthentication, HttpRequest, ItemId, Method, OAuth2Auth, OAuth2Grant,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use gpui::{AppContext, Entity, TestAppContext};
use http_engine::oauth2_pkce::authorize;
use http_engine::oauth2_tokens::{OAuthTokenMissing, token_key};
use http_engine::{HttpClient, PipelineError, ReqwestTransport, SendInput};
use oauth_idp::{API_GREETING, CLIENT_ID, FakeBrowser, TestIdp, runtime};
use secrets::{MemorySecretStore, SecretKey, SecretStore};
use sha2::{Digest as _, Sha256};
use variables::{ScopeKind, ScopeStack};

/// A public desktop client (no secret) using the authorization code grant with PKCE.
fn pkce_auth(idp: &TestIdp) -> OAuth2Auth {
    OAuth2Auth {
        grant: OAuth2Grant::AuthorizationCode {
            auth_url: idp.authorize_url(),
            use_pkce: true,
        },
        token_url: idp.token_url(),
        client_id: CLIENT_ID.to_string(),
        client_secret: String::new(),
        scope: "profile".to_string(),
        client_authentication: ClientAuthentication::Body,
        ..OAuth2Auth::default()
    }
}

fn get_request(id: ItemId, url: String, auth: Auth) -> HttpRequest {
    HttpRequest {
        id,
        name: "protected endpoint".to_string(),
        method: Method::Get,
        url,
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn send_input(request: HttpRequest, keychain: &Arc<MemorySecretStore>) -> SendInput {
    let secrets: Arc<dyn SecretStore> = keychain.clone();
    SendInput {
        request,
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets,
        secret_key: Arc::new(|_kind: ScopeKind, _name: &str| -> Option<SecretKey> { None }),
    }
}

async fn send(
    cx: &mut TestAppContext,
    client: &Entity<HttpClient>,
    request: HttpRequest,
    keychain: &Arc<MemorySecretStore>,
) -> Result<http_engine::SendOutcome, PipelineError> {
    let input = send_input(request, keychain);
    client
        .update(cx, |client, cx| client.send_request(input, cx))
        .await
}

fn body_text(outcome: &http_engine::SendOutcome) -> String {
    match &outcome.response.body {
        http_engine::ResponseBody::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        other => panic!("an in-memory body, got {other:?}"),
    }
}

#[gpui::test]
async fn oauth_pkce_against_local_idp(cx: &mut TestAppContext) {
    // The flow crosses real loopback sockets on the test's tokio runtime.
    cx.executor().allow_parking();
    let runtime = runtime();
    let idp = TestIdp::start(&runtime, None, 3600);
    let other = TestIdp::start(&runtime, None, 3600);
    let auth = pkce_auth(&idp);

    // Obtain: the real browser flow, with its loopback listener.
    let transport = Arc::new(ReqwestTransport::new(runtime.handle().clone()));
    let browser = FakeBrowser::default();
    let tokens = authorize(
        &auth,
        transport.as_ref(),
        runtime.handle(),
        browser.opener(runtime.handle().clone()),
    )
    .await
    .expect("the authorization code flow with PKCE yields a token");

    let opened = browser.only_opened();
    let query: BTreeMap<String, String> = opened.query_pairs().into_owned().collect();
    assert_eq!(
        query.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    let challenge = query.get("code_challenge").expect("a challenge").clone();
    assert_eq!(
        idp.challenges(),
        vec![challenge.clone()],
        "one authorize request"
    );
    let visits = browser.visits().await;
    assert_eq!(visits.len(), 1, "the browser made one visit");
    let visit = &visits[0];
    assert_eq!(
        visit.final_url.host_str(),
        Some("127.0.0.1"),
        "the provider's redirect landed on the loopback callback"
    );
    assert_eq!(visit.final_url.path(), "/callback");
    assert_eq!(visit.status, 200, "the callback page reports success");
    for code in idp.issued_codes() {
        assert!(
            !visit.body.contains(&code),
            "the callback page reflects no code"
        );
    }

    let token_requests = idp.token_requests();
    assert_eq!(token_requests.len(), 1, "one code exchange");
    let exchange = &token_requests[0];
    assert_eq!(exchange.status, 200, "the provider accepted the exchange");
    assert_eq!(exchange.field("grant_type"), Some("authorization_code"));
    assert_eq!(
        exchange.field("code"),
        idp.issued_codes().first().map(String::as_str),
        "the code the provider issued is the one redeemed"
    );
    let verifier = exchange
        .field("code_verifier")
        .expect("the verifier is sent");
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)),
        challenge,
        "the verifier is the one the S256 challenge was made from"
    );
    assert_eq!(
        exchange.field("redirect_uri"),
        query.get("redirect_uri").map(String::as_str),
        "the exchange names the authorize request's redirect URI"
    );
    assert!(
        tokens.refresh_token.is_some(),
        "the provider issued a refresh token"
    );

    // Store: through the client's registry, keyed by the app's workspace key.
    let scratch = tempfile::tempdir().expect("the scratch directory opens");
    let canonical = std::fs::canonicalize(scratch.path()).expect("the folder exists");
    let workspace_key =
        pustman::scope_wiring::workspace_key(&ItemId::new().to_string(), &canonical);
    let keychain = Arc::new(MemorySecretStore::new());
    let client = cx.new(|_| {
        let mut client = HttpClient::new(transport.clone());
        client.set_workspace_key(workspace_key.clone());
        client
    });
    let request_id = ItemId::new();
    let key = token_key(&workspace_key, &request_id, &auth.grant).expect("a valid key");
    let registry = client.read_with(cx, |client, _| client.oauth2_tokens());
    registry
        .save(keychain.as_ref(), &key, &auth, &tokens)
        .expect("the token is saved in the keychain");

    // Control: the endpoint really is protected.
    let anonymous = send(
        cx,
        &client,
        get_request(ItemId::new(), idp.api_url(), Auth::None),
        &keychain,
    )
    .await
    .expect("the anonymous send completes");
    assert_eq!(anonymous.response.status, 401, "no token, no access");

    // Use: the stored token reaches the protected endpoint.
    let outcome = send(
        cx,
        &client,
        get_request(request_id, idp.api_url(), Auth::OAuth2(auth.clone())),
        &keychain,
    )
    .await
    .expect("the send with the token completes");
    assert_eq!(outcome.response.status, 200, "the issued token is accepted");
    assert!(body_text(&outcome).contains(API_GREETING));
    let api_requests = idp.api_requests();
    assert_eq!(
        api_requests
            .last()
            .and_then(|request| request.authorization.clone()),
        Some(format!("Bearer {}", tokens.access_token)),
        "the protected endpoint saw the issued token"
    );

    // API-origin binding: the token is now bound to the provider's API origin; a request
    // to another origin is refused before anything goes out.
    let elsewhere = send(
        cx,
        &client,
        get_request(request_id, other.api_url(), Auth::OAuth2(auth.clone())),
        &keychain,
    )
    .await;
    assert!(
        matches!(
            elsewhere,
            Err(PipelineError::OAuthTokenMissing {
                reason: OAuthTokenMissing::BoundToDifferentApi
            })
        ),
        "a second request to another origin is refused: {elsewhere:?}"
    );
    assert!(
        other.api_requests().is_empty(),
        "the other origin never saw the token"
    );

    // Provider binding: a request whose auth now names another token URL neither sends
    // the token nor posts anything to that provider.
    let mut rebound = auth.clone();
    rebound.token_url = other.token_url();
    let wrong_provider = send(
        cx,
        &client,
        get_request(request_id, idp.api_url(), Auth::OAuth2(rebound)),
        &keychain,
    )
    .await;
    assert!(
        matches!(
            wrong_provider,
            Err(PipelineError::OAuthTokenMissing {
                reason: OAuthTokenMissing::IssuedForDifferentProvider
            })
        ),
        "a token is never used for another provider: {wrong_provider:?}"
    );
    assert!(
        other.token_requests().is_empty(),
        "the other provider got no POST"
    );
    assert_eq!(
        idp.api_requests().len(),
        api_requests.len(),
        "neither refused send reached the API"
    );
}

/// The provider is not a pushover: a code redeemed with any verifier but its own is
/// refused, and a code is good once. Without this, the flow test above could pass with a
/// client that sent a wrong verifier.
#[test]
fn test_idp_redeems_a_code_only_with_its_own_verifier() {
    let runtime = runtime();
    let idp = TestIdp::start(&runtime, None, 3600);
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
    let redirect_uri = "http://127.0.0.1:9/callback";

    let (plain_status, codes) = runtime.block_on(async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("a client");
        let authorize = |method: &'static str| {
            let mut url = url::Url::parse(&idp.authorize_url()).expect("a URL");
            url.query_pairs_mut()
                .append_pair("response_type", "code")
                .append_pair("client_id", CLIENT_ID)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("state", "state-example")
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", method);
            client.get(url).send()
        };
        let plain = authorize("plain").await.expect("the provider answers");
        let location = plain
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(
            location.contains("error=invalid_request"),
            "plain is refused"
        );
        authorize("S256").await.expect("the provider answers");
        authorize("S256").await.expect("the provider answers");
        (plain.status().as_u16(), idp.issued_codes())
    });
    assert_eq!(plain_status, 302);
    assert_eq!(codes.len(), 2, "a code only for an S256 challenge");

    let redeem = |code: &str, verifier: &str| {
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("client_id", CLIENT_ID)
            .append_pair("code_verifier", verifier)
            .finish();
        let token_url = idp.token_url();
        runtime.block_on(async move {
            let client = reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("a client");
            client
                .post(token_url)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(form)
                .send()
                .await
                .expect("the provider answers")
                .status()
                .as_u16()
        })
    };
    assert_eq!(
        redeem(&codes[0], "a-wrong-verifier-REDACTED-example-000000000"),
        400
    );
    assert_eq!(
        redeem(&codes[0], verifier),
        400,
        "a code is good once, even after a failure"
    );
    assert_eq!(
        redeem(&codes[1], verifier),
        200,
        "its own verifier redeems a fresh code"
    );
    assert_eq!(redeem(&codes[1], verifier), 400, "and only once");
}
