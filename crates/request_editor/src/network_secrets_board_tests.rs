//! The network secret dialogs as boards 26:418, 26:1065, 26:1634 and 26:2194 draw them:
//! "Remove…" only while the named entry exists, its confirm step, and the value's
//! Show/Hide toggle.

use std::sync::Arc;

use api_model::SecretRef;
use gpui::{Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use http_engine::proxy::network_secret_key;
use pustman_actions::request::{SetCertificatePassphrase, SetProxyPassword};
use secrets::{MemorySecretStore, SecretStore, SecretValue};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{
    CANCEL_BUTTON_SELECTOR, NetworkSecretModal, NetworkSecretsInputs, REMOVE_BUTTON_SELECTOR,
    REVEAL_BUTTON_SELECTOR, install_inputs,
};

const FAKE_SECRET: &str = "pass-REDACTED-example";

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

fn open_modal(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<NetworkSecretModal> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, _| {
            workspace.modal_layer().active_modal::<NetworkSecretModal>()
        })
    })
    .expect("the dialog is open")
}

fn type_text(cx: &mut VisualTestContext, text: &str) {
    cx.simulate_input(text);
    cx.run_until_parked();
    draw_window(cx);
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(selector).expect("the control is on screen");
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_remove_is_offered_only_while_the_named_entry_exists(cx: &mut TestAppContext) {
    let store = Arc::new(MemorySecretStore::new());
    let key = network_secret_key(&SecretRef::new("corp-proxy")).expect("a valid entry name");
    store
        .set(&key, &SecretValue::new(format!("svc:{FAKE_SECRET}")))
        .expect("the fixture entry is stored");
    let (workspace, cx) = secrets_window(cx, Arc::clone(&store));
    cx.dispatch_action(SetProxyPassword);
    cx.run_until_parked();
    draw_window(cx);
    let modal = open_modal(&workspace, cx);
    assert!(
        cx.debug_bounds(REMOVE_BUTTON_SELECTOR).is_none(),
        "no name yet: nothing to remove"
    );

    type_text(cx, "corp-proxy");
    assert!(cx.read(|cx| modal.read(cx).has_saved_value()));
    assert!(
        cx.debug_bounds(REMOVE_BUTTON_SELECTOR).is_some(),
        "the saved entry can be removed"
    );

    click(REMOVE_BUTTON_SELECTOR, cx);
    assert!(
        cx.read(|cx| modal.read(cx).confirming_remove),
        "Remove… asks first"
    );
    click(CANCEL_BUTTON_SELECTOR, cx);
    assert!(
        !cx.read(|cx| modal.read(cx).confirming_remove),
        "Keep it steps back"
    );
    assert!(store.get(&key).is_ok(), "nothing was removed");

    let name = cx.read(|cx| modal.read(cx).name.clone());
    cx.update(|_window, cx| name.update(cx, |input, cx| input.set_text("corp-other", cx)));
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(REMOVE_BUTTON_SELECTOR).is_none(),
        "an unknown name has nothing to remove"
    );
}

#[gpui::test]
fn test_show_reveals_the_value_and_hide_masks_it_again(cx: &mut TestAppContext) {
    let store = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = secrets_window(cx, store);
    cx.dispatch_action(SetCertificatePassphrase);
    cx.run_until_parked();
    draw_window(cx);
    let modal = open_modal(&workspace, cx);
    let value = cx.read(|cx| modal.read(cx).value_input().clone());
    cx.update(|window, cx| {
        let focus = value.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    type_text(cx, FAKE_SECRET);
    let display = |cx: &mut VisualTestContext| {
        cx.read(|cx| modal.read(cx).value_input().read(cx).display_text())
    };
    assert_ne!(display(cx), FAKE_SECRET, "masked at first");

    click(REVEAL_BUTTON_SELECTOR, cx);
    assert_eq!(display(cx), FAKE_SECRET, "Show reveals the value");
    assert_eq!(
        cx.read(|cx| value.read(cx).text()),
        "",
        "the masked twin keeps no copy"
    );

    click(REVEAL_BUTTON_SELECTOR, cx);
    assert_ne!(display(cx), FAKE_SECRET, "Hide masks it again");
    assert_eq!(cx.read(|cx| value.read(cx).text()), FAKE_SECRET);
}
