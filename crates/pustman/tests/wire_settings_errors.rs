//! A settings file that cannot be applied — here a malformed `network`
//! section — is shown to the user as exactly one error toast, naming where the problem is
//! and never a value from the file, and the HTTP client keeps sending with the last good
//! network settings. Driven through the app's own wiring (`pustman::init_with_store` →
//! `init_settings`' reporter, `pustman::wire_network_settings`).

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helper fns below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{Auth, Body, HttpRequest, ItemId, Method, ProxyMode, ProxyScheme, SecretRef};
use gpui::{AppContext, TestAppContext};
use http_engine::{FakeTransport, HttpClient, SendInput};
use pustman::{StartupProblems, StoreLocation};
use secrets::MemorySecretStore;
use settings::SettingsStore;
use storage::LocalStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use variables::ScopeStack;
use workspace::Workspace;

const GOOD: &str = r#"{"network": {"proxy": {
    "mode": "manual", "scheme": "http", "host": "proxy.example.test", "port": 3128,
    "auth_secret": "corp-proxy"
}}}"#;

/// A port pasted as a string — a value that must never reach the message.
const MALFORMED: &str = "{\"network\": {\"proxy\": {\n  \"mode\": \"manual\", \"scheme\": \"http\",\n  \"host\": \"proxy.example.test\", \"port\": \"fake-proxy-password\"\n}}}";

fn send_input() -> SendInput {
    SendInput {
        request: HttpRequest {
            id: ItemId::new(),
            name: "settings error wire test".to_string(),
            method: Method::Get,
            url: "https://api.example.test/".to_string(),
            params: Vec::new(),
            path_variables: Vec::new(),
            headers: Vec::new(),
            body: Body::None,
            auth: Auth::Inherit,
            settings: None,
            examples: Vec::new(),
            extra: BTreeMap::new(),
        },
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_, _| None),
    }
}

fn manual_proxy() -> ProxyMode {
    ProxyMode::Manual {
        scheme: ProxyScheme::Http,
        host: "proxy.example.test".to_string(),
        port: 3128,
        auth_secret: Some(SecretRef::new("corp-proxy")),
    }
}

#[gpui::test]
fn test_a_malformed_network_section_is_one_toast_and_sends_keep_the_last_good_settings(
    cx: &mut TestAppContext,
) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(store)));
    let transport = FakeTransport::new(cx.executor());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let _network_wire = cx.update(|cx| pustman::wire_network_settings(&client, cx));

    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.run_until_parked();
    let toasts =
        |cx: &mut gpui::VisualTestContext| cx.read(|cx| workspace.read(cx).toasts().read(cx).len());

    cx.update(|_window, cx| {
        assert_eq!(SettingsStore::reload(cx, Some(GOOD)), Ok(()));
    });
    cx.run_until_parked();
    let before = toasts(cx);

    // The same broken file read twice (the watcher re-applies on every change) is one
    // notification, not one per tick.
    for _ in 0..2 {
        cx.update(|_window, cx| {
            assert!(SettingsStore::reload(cx, Some(MALFORMED)).is_err());
        });
        cx.run_until_parked();
    }
    assert_eq!(toasts(cx), before + 1, "exactly one notification");

    let error = cx
        .update(|_window, cx| SettingsStore::last_error(cx))
        .expect("the error is recorded");
    let message = format!("Settings could not be applied ({error}). Network settings unchanged.");
    assert!(!message.contains("fake-proxy-password"), "{message}");
    draw_window(cx);
    assert!(
        cx.debug_bounds(toast_message_selector(&message).leak())
            .is_some(),
        "the toast is on screen: {message}"
    );

    let _outcome = client.update(cx, |client, cx| client.send_request(send_input(), cx));
    cx.run_until_parked();
    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].settings.network.proxy.mode,
        manual_proxy(),
        "the send keeps the last good network settings"
    );
}
