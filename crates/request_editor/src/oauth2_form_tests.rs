//! The Auth tab's OAuth 2.0 form, against a fake identity provider: the
//! `FakeTransport` the client sends through answers the token request. The tab is driven
//! through the handlers its buttons run. Fixture credentials and tokens are obviously
//! fake (`.agents/rules/tests.md`).

use std::sync::Arc;

use api_model::{Auth, HttpRequest, OAuth2Auth, OAuth2Grant};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use secrets::{MemorySecretStore, SecretStore};
use ui::test_support::{draw_window, init_test};

use super::{GrantKind, OAUTH2_ERROR_SELECTOR, OAUTH2_STATUS_SELECTOR};
use crate::auth_tab::AuthTab;
use crate::send::set_http_client;
use crate::{RequestEditor, SecretSources};

pub(crate) const TOKEN_URL: &str = "https://idp.example.test/token";
pub(crate) const ACCESS_TOKEN: &str = "access-token-REDACTED-example-0001";
pub(crate) const CLIENT_SECRET: &str = "client-secret-REDACTED-example";
pub(crate) const WORKSPACE_KEY: &str = "workspace-under-test";

/// A client-credentials auth at [`TOKEN_URL`].
pub(crate) fn client_credentials() -> Auth {
    Auth::OAuth2(OAuth2Auth {
        grant: OAuth2Grant::ClientCredentials,
        token_url: TOKEN_URL.to_string(),
        client_id: "client-id-example".to_string(),
        client_secret: CLIENT_SECRET.to_string(),
        ..OAuth2Auth::default()
    })
}

/// The token endpoint's success answer, valid for an hour.
pub(crate) fn token_reply() -> String {
    serde_json::json!({
        "access_token": ACCESS_TOKEN,
        "token_type": "Bearer",
        "expires_in": 3600,
    })
    .to_string()
}

/// What the test opened: the editor, its Auth tab, the client and the keychain.
pub(crate) struct Opened<'a> {
    pub editor: Entity<RequestEditor>,
    pub tab: Entity<AuthTab>,
    pub client: Entity<HttpClient>,
    pub secrets: Arc<MemorySecretStore>,
    pub cx: &'a mut VisualTestContext,
}

/// A request tab carrying `auth`, sending through `transport` with a workspace key set
/// (`None`: unset), its secrets in a memory keychain, the Auth tab shown.
pub(crate) fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    auth: Auth,
    workspace_key: Option<&str>,
) -> Opened<'a> {
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.url = "https://api.example.test/v1/orders".to_string();
    request.auth = auth;
    let client = cx.new(|_| {
        let mut client = HttpClient::new(Arc::new(transport.clone()));
        if let Some(key) = workspace_key {
            client.set_workspace_key(key.to_string());
        }
        client
    });
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        set_http_client(client.clone(), cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    let secrets = Arc::new(MemorySecretStore::new());
    let store: Arc<dyn SecretStore> = secrets.clone();
    editor.update(cx, |editor, cx| {
        editor.set_secret_sources(
            SecretSources {
                store,
                key_of: Arc::new(|_, _| None),
            },
            cx,
        );
    });
    draw_window(cx);
    let strip_tab = cx
        .debug_bounds("request-tab-auth")
        .expect("the Auth tab is in the request tab strip");
    cx.simulate_click(strip_tab.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    let tab = cx.read(|cx| editor.read(cx).auth_tab().clone());
    Opened {
        editor,
        tab,
        client,
        secrets,
        cx,
    }
}

/// Press "Get new access token" and let the flow finish.
pub(crate) fn get_new_token(tab: &Entity<AuthTab>, cx: &mut VisualTestContext) {
    tab.update(cx, |tab, cx| tab.request_oauth2_token(cx));
    cx.run_until_parked();
    draw_window(cx);
}

/// The status line as it reads.
pub(crate) fn status(tab: &Entity<AuthTab>, cx: &VisualTestContext) -> String {
    cx.read(|cx| tab.read(cx).oauth2.status_text(cx).to_string())
}

#[gpui::test]
fn get_token_shows_valid_until(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, token_reply());
    let opened = open_editor(cx, &transport, client_credentials(), Some(WORKSPACE_KEY));
    let (tab, cx) = (opened.tab, opened.cx);
    assert_eq!(status(&tab, cx), "No token");

    get_new_token(&tab, cx);

    let requests = transport.requests();
    assert_eq!(requests.len(), 1, "one token request");
    assert_eq!(requests[0].url.as_str(), TOKEN_URL);
    let status = status(&tab, cx);
    assert!(
        status.starts_with("Bearer token valid until ") && status.ends_with(" UTC"),
        "{status}"
    );
    assert!(!status.contains(ACCESS_TOKEN), "the token is never shown");
    assert!(cx.debug_bounds(OAUTH2_STATUS_SELECTOR).is_some());
    assert!(cx.debug_bounds(OAUTH2_ERROR_SELECTOR).is_none());
}

#[gpui::test]
fn implicit_grant_labelled_legacy(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let implicit = Auth::OAuth2(OAuth2Auth {
        grant: OAuth2Grant::Implicit {
            auth_url: "https://idp.example.test/authorize".to_string(),
        },
        client_id: "client-id-example".to_string(),
        ..OAuth2Auth::default()
    });
    let opened = open_editor(cx, &transport, implicit, Some(WORKSPACE_KEY));
    let (tab, cx) = (opened.tab, opened.cx);

    assert_eq!(GrantKind::Implicit.label(), "Implicit (legacy)");
    assert_eq!(
        GrantKind::ALL.last(),
        Some(&GrantKind::Implicit),
        "the picker lists the legacy grant last"
    );
    assert_eq!(
        cx.read(|cx| tab.read(cx).oauth2.grant()),
        GrantKind::Implicit
    );
    assert!(
        cx.debug_bounds("auth-oauth2-legacy").is_some(),
        "the form flags the implicit grant as legacy"
    );

    tab.update(cx, |tab, cx| {
        tab.set_oauth2_grant(GrantKind::AuthorizationCode, cx);
    });
    draw_window(cx);
    assert!(
        cx.debug_bounds("auth-oauth2-legacy").is_none(),
        "only the implicit grant carries the flag"
    );
}

#[gpui::test]
fn idp_error_shown_inline(cx: &mut TestAppContext) {
    let refusal = serde_json::json!({
        "error": "invalid_client",
        "error_description": "Client authentication failed",
    })
    .to_string();
    let transport = FakeTransport::with_response(cx.executor(), 401, refusal);
    let opened = open_editor(cx, &transport, client_credentials(), Some(WORKSPACE_KEY));
    let (tab, cx) = (opened.tab, opened.cx);

    get_new_token(&tab, cx);

    let error = cx
        .read(|cx| tab.read(cx).oauth2.error())
        .expect("the failure shows");
    assert_eq!(
        error.as_ref(),
        "The token endpoint refused the request (401 invalid_client): Client authentication failed"
    );
    assert!(!error.contains(CLIENT_SECRET));
    assert!(cx.debug_bounds(OAUTH2_ERROR_SELECTOR).is_some(), "inline");
    assert_eq!(status(&tab, cx), "No token");
    assert!(!cx.read(|cx| tab.read(cx).oauth2.is_obtaining()));
}

#[gpui::test]
fn clear_token_removes_it(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, token_reply());
    let opened = open_editor(cx, &transport, client_credentials(), Some(WORKSPACE_KEY));
    let (editor, tab, client, secrets, cx) = (
        opened.editor,
        opened.tab,
        opened.client,
        opened.secrets,
        opened.cx,
    );
    get_new_token(&tab, cx);
    let request_id = cx.read(|cx| editor.read(cx).draft().id);
    let key = cx
        .read(|cx| {
            client
                .read(cx)
                .oauth2_token_key(&request_id, &OAuth2Grant::ClientCredentials)
        })
        .expect("a workspace key is set");
    assert!(secrets.get(&key).is_ok(), "the token is in the keychain");

    // The first press only asks.
    tab.update_in(cx, |tab, window, cx| tab.ask_clear_oauth2_token(window, cx));
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        secrets.get(&key).is_ok(),
        "nothing deleted before confirming"
    );
    assert!(
        cx.read(|cx| tab.read(cx).oauth2.confirm_clear),
        "the confirmation shows"
    );

    tab.update(cx, |tab, cx| tab.confirm_clear_oauth2_token(cx));
    cx.run_until_parked();
    draw_window(cx);

    assert!(secrets.get(&key).is_err(), "the keychain entry is gone");
    assert_eq!(status(&tab, cx), "No token");
}
