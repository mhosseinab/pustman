//! The network secrets are driven the way a user drives them: `request::SetProxyPassword`
//! and `request::SetCertificatePassphrase` through GPUI's action dispatch, every field
//! typed through the platform's text input, Tab between fields and Enter to save. A
//! `secrets::MemorySecretStore` stands in for the OS keychain under the same
//! `SecretStore` contract, and the keys read back are the engine's own
//! (`http_engine::proxy::network_secret_key`), so a write under any other key fails them.
//! The "Bypass proxy" switch is clicked in a real Settings tab and read back from the
//! request draft.

use std::sync::Arc;

use api_model::{HttpRequest, RequestSettings, SecretRef};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use http_engine::proxy::network_secret_key;
use http_engine::{FakeTransport, HttpClient};
use pustman_actions::request::{SetCertificatePassphrase, SetProxyPassword};
use secrets::{MemorySecretStore, SecretStore};
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{NetworkSecretKind, NetworkSecretModal, NetworkSecretsInputs, install_inputs};
use crate::RequestEditor;
use crate::send::set_http_client;
use crate::settings_tab::{PROXY_BYPASS_DEFAULT_SELECTOR, PROXY_BYPASS_SWITCH_SELECTOR};

/// The fixture password — obviously fake (`.agents/rules/tests.md`), and carrying a `:`
/// so a write that does not keep the username separator would split it wrongly.
const FAKE_PASSWORD: &str = "pass:REDACTED-example";

/// The fixture PFX passphrase.
const FAKE_PASSPHRASE: &str = "passphrase-REDACTED-example";

/// A workspace window with this crate wired to `store`, drawn and active.
fn secrets_window(
    cx: &mut TestAppContext,
    store: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        install_inputs(
            cx,
            NetworkSecretsInputs {
                secret_store: store,
            },
        );
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    (workspace, cx)
}

/// The secret dialog the workspace's modal layer is showing, if one is open.
fn open_modal(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<NetworkSecretModal>> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, _| {
            workspace.modal_layer().active_modal::<NetworkSecretModal>()
        })
    })
}

/// Type `text` into the focused field, then draw so the next key lands.
fn type_text(cx: &mut VisualTestContext, text: &str) {
    cx.simulate_input(text);
    cx.run_until_parked();
    draw_window(cx);
}

/// Tab to the next field of the dialog.
fn next_field(cx: &mut VisualTestContext) {
    press_key(cx, "tab");
    cx.run_until_parked();
    draw_window(cx);
}

/// Whether a toast saying exactly `message` is on screen.
fn toast_shown(cx: &mut VisualTestContext, message: &str) -> bool {
    draw_window(cx);
    cx.debug_bounds(toast_message_selector(message).leak())
        .is_some()
}

#[gpui::test]
fn proxy_password_written_to_secret_store(cx: &mut TestAppContext) {
    let store = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = secrets_window(cx, Arc::clone(&store));

    cx.dispatch_action(SetProxyPassword);
    cx.run_until_parked();
    draw_window(cx);
    let modal = open_modal(&workspace, cx).expect("request::SetProxyPassword opens the dialog");
    assert_eq!(
        cx.read(|cx| modal.read(cx).kind()),
        NetworkSecretKind::ProxyCredentials
    );

    // Keychain entry name, then username, then the masked password; Enter saves.
    type_text(cx, "corp-proxy");
    next_field(cx);
    type_text(cx, "alice");
    next_field(cx);
    type_text(cx, FAKE_PASSWORD);
    let password_display = cx.read(|cx| modal.read(cx).value_input().read(cx).display_text());
    assert!(
        !password_display.contains("REDACTED"),
        "the password field masks what was typed, showing {password_display:?}"
    );
    press_key(cx, "enter");
    cx.run_until_parked();

    let key = network_secret_key(&SecretRef::new("corp-proxy")).expect("a valid entry name");
    let stored = store
        .get(&key)
        .expect("the proxy credentials are in the keychain under the engine's key");
    assert_eq!(
        stored.expose(),
        format!("alice:{FAKE_PASSWORD}"),
        "stored as `username:password`, the format the proxy transport reads"
    );
    assert!(
        open_modal(&workspace, cx).is_none(),
        "the dialog closes once the write is on its way"
    );
    let saved = super::saved_message(NetworkSecretKind::ProxyCredentials, "corp-proxy");
    assert!(
        !saved.contains(FAKE_PASSWORD),
        "the toast never shows the value"
    );
    assert!(saved.contains("corp-proxy"), "the toast names the secret");
    assert!(toast_shown(cx, &saved), "a success toast confirms the save");
}

#[gpui::test]
fn passphrase_modal_clears_value_after_save(cx: &mut TestAppContext) {
    let store = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = secrets_window(cx, Arc::clone(&store));

    cx.dispatch_action(SetCertificatePassphrase);
    cx.run_until_parked();
    draw_window(cx);
    let modal =
        open_modal(&workspace, cx).expect("request::SetCertificatePassphrase opens the dialog");
    assert_eq!(
        cx.read(|cx| modal.read(cx).kind()),
        NetworkSecretKind::CertificatePassphrase
    );
    let value_input = cx.read(|cx| modal.read(cx).value_input().clone());
    assert!(
        cx.read(|cx| value_input.read(cx).is_masked()),
        "the passphrase field is masked"
    );

    type_text(cx, "client-pfx");
    next_field(cx);
    type_text(cx, FAKE_PASSPHRASE);
    assert_eq!(
        cx.read(|cx| value_input.read(cx).text()),
        FAKE_PASSPHRASE,
        "the field holds what was typed until the save"
    );
    press_key(cx, "enter");
    cx.run_until_parked();

    assert_eq!(
        cx.read(|cx| value_input.read(cx).text()),
        "",
        "the passphrase is cleared from the field once it is handed to the keychain"
    );
    let key = network_secret_key(&SecretRef::new("client-pfx")).expect("a valid entry name");
    assert_eq!(
        store
            .get(&key)
            .expect("the passphrase is in the keychain")
            .expose(),
        FAKE_PASSPHRASE,
        "the passphrase lands under the key the certificate loader reads"
    );
    assert!(
        open_modal(&workspace, cx).is_none(),
        "the dialog closes after the save"
    );
    let saved = super::saved_message(NetworkSecretKind::CertificatePassphrase, "client-pfx");
    assert!(toast_shown(cx, &saved), "a success toast confirms the save");
}

#[gpui::test]
fn bypass_toggle_saves_setting(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        set_http_client(client, cx);
    });
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.url = String::from("https://example.com/ping");
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    // Room for the whole Settings form under the request half of the split.
    cx.simulate_resize(size(px(1440.), px(1800.)));
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);

    let click = |selector: &'static str, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).expect("the control is on screen");
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        draw_window(cx);
    };
    let draft_settings = |cx: &VisualTestContext| -> RequestSettings {
        cx.read(|cx| editor.read(cx).draft().settings.clone().unwrap_or_default())
    };

    click("request-tab-settings", cx);
    assert_eq!(
        draft_settings(cx).proxy_bypass,
        None,
        "a new request inherits"
    );

    click(PROXY_BYPASS_SWITCH_SELECTOR, cx);
    assert_eq!(
        draft_settings(cx).proxy_bypass,
        Some(true),
        "turning the switch on pins the bypass for this request"
    );

    click(PROXY_BYPASS_SWITCH_SELECTOR, cx);
    assert_eq!(
        draft_settings(cx).proxy_bypass,
        Some(false),
        "turning it off pins the request to the proxy"
    );

    click(PROXY_BYPASS_DEFAULT_SELECTOR, cx);
    assert_eq!(
        draft_settings(cx).proxy_bypass,
        None,
        "\"use global default\" goes back to inheriting"
    );
}
