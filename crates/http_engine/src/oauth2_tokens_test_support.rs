//! Shared fixtures for the OAuth 2.0 token tests: a request with OAuth 2.0 auth, a
//! keychain holding its token, and one client sending through a scripted transport.
//! Fixture tokens are obviously fake (`.agents/rules/tests.md`).

use std::sync::Arc;

use api_model::{Auth, Body, HttpRequest, ItemId, Method, OAuth2Auth, OAuth2Grant};
use gpui::{AppContext, Entity, TestAppContext};
use secrets::{MemorySecretStore, SecretKey, SecretStore};
use time::OffsetDateTime;
use variables::{ScopeKind, ScopeStack};

use crate::oauth2_grants::TokenSet;
use crate::oauth2_tokens::token_key;
use crate::{FakeTransport, HttpClient, RequestBody, ResolvedRequest, SendInput};

pub(crate) const TOKEN_URL: &str = "https://idp.example.test/token";
pub(crate) const API_URL: &str = "https://api.example.test/items";
pub(crate) const ACCESS_TOKEN: &str = "access-token-REDACTED-example-0001";
pub(crate) const REFRESHED_TOKEN: &str = "access-token-REDACTED-example-0002";
pub(crate) const REFRESH_TOKEN: &str = "refresh-token-REDACTED-example-0001";
pub(crate) const CLIENT_SECRET: &str = "client-secret-REDACTED-example";
/// The installation key of the workspace the tests' client sends from.
pub(crate) const WORKSPACE_KEY: &str = "workspace-under-test";

/// A GET to [`API_URL`] whose own auth is OAuth 2.0 client credentials at [`TOKEN_URL`].
pub(crate) fn oauth2_request() -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "oauth2 token test".to_string(),
        method: Method::Get,
        url: API_URL.to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::OAuth2(OAuth2Auth {
            grant: OAuth2Grant::ClientCredentials,
            token_url: TOKEN_URL.to_string(),
            client_id: "client-id-example".to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            ..OAuth2Auth::default()
        }),
        settings: None,
        examples: Vec::new(),
        extra: Default::default(),
    }
}

/// A token set expiring `expires_in` from now (`None`: the server did not say).
pub(crate) fn token_set(
    access_token: &str,
    expires_in: Option<time::Duration>,
    refresh_token: Option<&str>,
) -> TokenSet {
    TokenSet {
        access_token: access_token.to_string(),
        token_type: "Bearer".to_string(),
        expires_at: expires_in.map(|expires_in| OffsetDateTime::now_utc() + expires_in),
        refresh_token: refresh_token.map(str::to_string),
        scope: None,
    }
}

/// `request`'s OAuth 2.0 auth.
pub(crate) fn auth_of(request: &HttpRequest) -> &OAuth2Auth {
    let Auth::OAuth2(auth) = &request.auth else {
        panic!("an OAuth 2.0 request");
    };
    auth
}

/// The keychain key of `request`'s token.
pub(crate) fn key_of(request: &HttpRequest) -> SecretKey {
    match token_key(WORKSPACE_KEY, &request.id, &auth_of(request).grant) {
        Ok(key) => key,
        Err(error) => panic!("a valid key: {error}"),
    }
}

/// A client over `transport`, sending from [`WORKSPACE_KEY`].
pub(crate) fn client(cx: &mut TestAppContext, transport: &FakeTransport) -> Entity<HttpClient> {
    cx.new(|_| {
        let mut client = HttpClient::new(Arc::new(transport.clone()));
        client.set_workspace_key(WORKSPACE_KEY.to_string());
        client
    })
}

/// Store `tokens` for `request` through `client`'s registry, issued by `request`'s own
/// token URL and client.
pub(crate) fn store_tokens(
    cx: &mut TestAppContext,
    client: &Entity<HttpClient>,
    secrets: &Arc<MemorySecretStore>,
    request: &HttpRequest,
    tokens: &TokenSet,
) {
    let registry = client.read_with(cx, |client, _| client.oauth2_tokens());
    let saved = registry.save(secrets.as_ref(), &key_of(request), auth_of(request), tokens);
    if let Err(error) = saved {
        panic!("the token is saved: {error}");
    }
}

/// Everything one send of `request` needs, reading secrets from `secrets`.
pub(crate) fn send_input(request: HttpRequest, secrets: &Arc<MemorySecretStore>) -> SendInput {
    let secrets: Arc<dyn SecretStore> = secrets.clone();
    SendInput {
        request,
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets,
        secret_key: Arc::new(|_kind: ScopeKind, _name: &str| -> Option<SecretKey> { None }),
    }
}

/// A token endpoint's success answer for `access_token`, valid for an hour.
pub(crate) fn token_reply(access_token: &str) -> String {
    serde_json::json!({
        "access_token": access_token,
        "token_type": "Bearer",
        "expires_in": 3600,
    })
    .to_string()
}

/// The `Authorization` value `request` carried, if any.
pub(crate) fn authorization(request: &ResolvedRequest) -> Option<&str> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case("authorization"))
        .map(|header| header.value.as_str())
}

/// `request`'s body text.
pub(crate) fn body_text(request: &ResolvedRequest) -> String {
    match &request.body {
        RequestBody::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        _ => String::new(),
    }
}
