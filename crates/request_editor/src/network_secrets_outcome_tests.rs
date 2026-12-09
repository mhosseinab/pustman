//! How a network secret dialog ends: a keychain that refuses the write is reported in a
//! toast, a confirmed Remove deletes the entry and says so, a username with `:` is
//! refused before anything is written, and every way of leaving without saving —
//! Cancel, Escape, a click outside — empties the fields that hold the value. Fixture
//! values are obviously fake (`.agents/rules/tests.md`).

use std::sync::Arc;

use api_model::SecretRef;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
use http_engine::proxy::network_secret_key;
use pustman_actions::request::SetProxyPassword;
use secrets::{MemorySecretStore, SecretError, SecretKey, SecretStore, SecretValue};
use text_input::TextInput;
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{
    CANCEL_BUTTON_SELECTOR, NetworkSecretKind, NetworkSecretModal, NetworkSecretsInputs,
    REMOVE_BUTTON_SELECTOR, failure_message, install_inputs, removed_message,
};

const FAKE_PASSWORD: &str = "pass-REDACTED-example";
const REFUSAL: &str = "the test keychain refuses to open";

/// A keychain that refuses every operation.
struct UnavailableStore;

fn refusal() -> SecretError {
    SecretError::BackendUnavailable {
        reason: REFUSAL.to_string(),
    }
}

impl SecretStore for UnavailableStore {
    fn get(&self, _key: &SecretKey) -> Result<SecretValue, SecretError> {
        Err(refusal())
    }

    fn set(&self, _key: &SecretKey, _value: &SecretValue) -> Result<(), SecretError> {
        Err(refusal())
    }

    fn delete(&self, _key: &SecretKey) -> Result<(), SecretError> {
        Err(refusal())
    }
}

fn secrets_window(
    cx: &mut TestAppContext,
    store: Arc<dyn SecretStore>,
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

fn type_text(cx: &mut VisualTestContext, text: &str) {
    cx.simulate_input(text);
    cx.run_until_parked();
    draw_window(cx);
}

fn next_field(cx: &mut VisualTestContext) {
    press_key(cx, "tab");
    cx.run_until_parked();
    draw_window(cx);
}

fn click_at(cx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>) {
    cx.simulate_click(position, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).expect("the control is on screen");
    click_at(cx, bounds.center());
}

fn toast_shown(cx: &mut VisualTestContext, message: &str) -> bool {
    draw_window(cx);
    cx.debug_bounds(toast_message_selector(message).leak())
        .is_some()
}

fn proxy_key() -> SecretKey {
    network_secret_key(&SecretRef::new("corp-proxy")).expect("a valid entry name")
}

/// Open the proxy dialog and fill name, username and password, leaving focus in the
/// password field. Returns the dialog and its username and password fields.
fn fill_proxy_dialog(
    workspace: &Entity<Workspace>,
    username: &str,
    cx: &mut VisualTestContext,
) -> (
    Entity<NetworkSecretModal>,
    Entity<TextInput>,
    Entity<TextInput>,
) {
    cx.dispatch_action(SetProxyPassword);
    cx.run_until_parked();
    draw_window(cx);
    let modal = open_modal(workspace, cx).expect("request::SetProxyPassword opens the dialog");
    type_text(cx, "corp-proxy");
    next_field(cx);
    type_text(cx, username);
    next_field(cx);
    type_text(cx, FAKE_PASSWORD);
    let (username_input, value_input) = cx.read(|cx| {
        let modal = modal.read(cx);
        (
            modal
                .username
                .clone()
                .expect("the proxy dialog has a username field"),
            modal.value.clone(),
        )
    });
    (modal, username_input, value_input)
}

fn field_text(cx: &VisualTestContext, input: &Entity<TextInput>) -> String {
    cx.read(|cx| input.read(cx).text())
}

#[gpui::test]
fn test_a_keychain_that_refuses_the_save_is_reported_in_a_toast(cx: &mut TestAppContext) {
    let (workspace, cx) = secrets_window(cx, Arc::new(UnavailableStore));
    let (_modal, _username, _value) = fill_proxy_dialog(&workspace, "alice", cx);

    press_key(cx, "enter");
    cx.run_until_parked();

    let expected = failure_message(
        NetworkSecretKind::ProxyCredentials,
        "corp-proxy",
        false,
        &refusal(),
    );
    assert!(expected.starts_with("Could not save"), "{expected}");
    assert!(
        !expected.contains(FAKE_PASSWORD),
        "the toast never shows the value"
    );
    assert!(
        toast_shown(cx, &expected),
        "the refused write reaches the user"
    );
}

#[gpui::test]
fn test_a_confirmed_remove_deletes_the_entry_and_says_so(cx: &mut TestAppContext) {
    let store = Arc::new(MemorySecretStore::new());
    store
        .set(
            &proxy_key(),
            &SecretValue::new(format!("svc:{FAKE_PASSWORD}")),
        )
        .expect("the fixture entry is stored");
    let (workspace, cx) = secrets_window(cx, store.clone());
    cx.dispatch_action(SetProxyPassword);
    cx.run_until_parked();
    draw_window(cx);
    type_text(cx, "corp-proxy");

    click(cx, REMOVE_BUTTON_SELECTOR);
    click(cx, REMOVE_BUTTON_SELECTOR);

    assert!(
        matches!(store.get(&proxy_key()), Err(SecretError::NotFound { .. })),
        "the confirmed Remove deleted the entry"
    );
    assert!(open_modal(&workspace, cx).is_none(), "the dialog closes");
    let removed = removed_message(NetworkSecretKind::ProxyCredentials, "corp-proxy");
    assert!(toast_shown(cx, &removed), "a toast confirms the removal");
}

#[gpui::test]
fn test_a_username_with_a_colon_is_refused_and_nothing_is_written(cx: &mut TestAppContext) {
    let store = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = secrets_window(cx, store.clone());
    let (modal, username, value) = fill_proxy_dialog(&workspace, "al:ice", cx);

    press_key(cx, "enter");
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        matches!(store.get(&proxy_key()), Err(SecretError::NotFound { .. })),
        "nothing reached the keychain"
    );
    assert!(
        open_modal(&workspace, cx).is_some(),
        "the dialog stays open to fix it"
    );
    let note = cx.read(|cx| modal.read(cx).errors.username.clone());
    assert_eq!(
        note.as_deref(),
        Some("A username cannot contain \":\"."),
        "the username field says why"
    );
    assert_eq!(
        field_text(cx, &username),
        "al:ice",
        "what was typed is kept"
    );
    assert_eq!(field_text(cx, &value), FAKE_PASSWORD);
}

/// Leave the filled dialog by `leave`, then check it closed with nothing written and the
/// value fields emptied.
fn assert_leaving_empties_the_fields(
    cx: &mut TestAppContext,
    leave: impl FnOnce(&mut VisualTestContext),
) {
    let store = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = secrets_window(cx, store.clone());
    let (modal, username, value) = fill_proxy_dialog(&workspace, "alice", cx);
    // Only the modal layer may keep the dialog alive, so its release runs on close.
    drop(modal);

    leave(cx);

    assert!(open_modal(&workspace, cx).is_none(), "the dialog closed");
    assert!(
        matches!(store.get(&proxy_key()), Err(SecretError::NotFound { .. })),
        "leaving writes nothing"
    );
    assert_eq!(field_text(cx, &username), "", "the username is emptied");
    assert_eq!(field_text(cx, &value), "", "the password is emptied");
}

#[gpui::test]
fn test_cancel_empties_the_value_fields(cx: &mut TestAppContext) {
    assert_leaving_empties_the_fields(cx, |cx| click(cx, CANCEL_BUTTON_SELECTOR));
}

#[gpui::test]
fn test_escape_empties_the_value_fields(cx: &mut TestAppContext) {
    assert_leaving_empties_the_fields(cx, |cx| {
        press_key(cx, "escape");
        cx.run_until_parked();
        draw_window(cx);
    });
}

#[gpui::test]
fn test_a_click_outside_empties_the_value_fields(cx: &mut TestAppContext) {
    assert_leaving_empties_the_fields(cx, |cx| click_at(cx, point(px(4.), px(4.))));
}
