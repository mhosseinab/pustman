//! The network secret dialogs ask before replacing an entry that exists, name the entry in
//! each question and lock its name while asking, and switch between the two dialogs.

use std::sync::Arc;

use api_model::SecretRef;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use http_engine::proxy::network_secret_key;
use pustman_actions::request::{SetCertificatePassphrase, SetProxyPassword};
use secrets::{MemorySecretStore, SecretStore, SecretValue};
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{
    CANCEL_BUTTON_SELECTOR, NetworkSecretKind, NetworkSecretModal, NetworkSecretsInputs,
    REMOVE_BUTTON_SELECTOR, SAVE_BUTTON_SELECTOR, install_inputs, question_selector,
    remove_question, replace_question,
};

/// What the proxy dialog finds already stored under the shared name.
const STORED_PROXY: &str = "svc:proxy-REDACTED-example";

/// The passphrase typed into the certificate dialog.
const FAKE_PASSPHRASE: &str = "passphrase-REDACTED-example";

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

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(selector).expect("the control is on screen");
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn dispatch(cx: &mut VisualTestContext, action: impl gpui::Action) {
    cx.dispatch_action(action);
    cx.run_until_parked();
    draw_window(cx);
}

/// A store holding proxy credentials under `shared`, and the key they sit under.
fn store_with_proxy_entry() -> (Arc<MemorySecretStore>, secrets::SecretKey) {
    let store = Arc::new(MemorySecretStore::new());
    let key = network_secret_key(&SecretRef::new("shared")).expect("a valid entry name");
    store
        .set(&key, &SecretValue::new(STORED_PROXY))
        .expect("the fixture entry is stored");
    (store, key)
}

/// Open the certificate dialog and fill in `shared` and the passphrase.
fn fill_certificate_dialog(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Entity<NetworkSecretModal> {
    dispatch(cx, SetCertificatePassphrase);
    let modal = open_modal(workspace, cx).expect("the dialog opens");
    type_text(cx, "shared");
    press_key(cx, "tab");
    cx.run_until_parked();
    draw_window(cx);
    type_text(cx, FAKE_PASSPHRASE);
    modal
}

#[gpui::test]
fn test_saving_over_an_existing_entry_asks_first_and_keep_it_leaves_it_alone(
    cx: &mut TestAppContext,
) {
    let (store, key) = store_with_proxy_entry();
    let (workspace, cx) = secrets_window(cx, Arc::clone(&store));
    let modal = fill_certificate_dialog(&workspace, cx);
    assert!(cx.read(|cx| modal.read(cx).has_saved_value()));

    click(SAVE_BUTTON_SELECTOR, cx);
    assert!(
        cx.read(|cx| modal.read(cx).confirming_replace),
        "Save over an existing entry asks first"
    );
    assert_eq!(
        store.get(&key).expect("the entry is still there").expose(),
        STORED_PROXY,
        "nothing is replaced before the answer"
    );

    click(CANCEL_BUTTON_SELECTOR, cx);
    assert!(!cx.read(|cx| modal.read(cx).confirming_replace));
    assert!(open_modal(&workspace, cx).is_some(), "Keep it steps back");
    assert_eq!(store.get(&key).expect("kept").expose(), STORED_PROXY);
}

#[gpui::test]
fn test_confirming_the_replace_writes_the_new_value(cx: &mut TestAppContext) {
    let (store, key) = store_with_proxy_entry();
    let (workspace, cx) = secrets_window(cx, Arc::clone(&store));
    fill_certificate_dialog(&workspace, cx);

    click(SAVE_BUTTON_SELECTOR, cx);
    click(SAVE_BUTTON_SELECTOR, cx);

    assert_eq!(
        store.get(&key).expect("the entry is there").expose(),
        FAKE_PASSPHRASE,
        "Replace writes the value"
    );
    assert!(open_modal(&workspace, cx).is_none(), "the dialog closes");
}

#[gpui::test]
fn test_a_new_entry_saves_without_asking(cx: &mut TestAppContext) {
    let store = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = secrets_window(cx, Arc::clone(&store));
    fill_certificate_dialog(&workspace, cx);

    click(SAVE_BUTTON_SELECTOR, cx);

    let key = network_secret_key(&SecretRef::new("shared")).expect("a valid entry name");
    assert_eq!(store.get(&key).expect("saved").expose(), FAKE_PASSPHRASE);
    assert!(open_modal(&workspace, cx).is_none());
}

#[gpui::test]
fn test_the_questions_name_the_entry_and_lock_its_name(cx: &mut TestAppContext) {
    let (store, _key) = store_with_proxy_entry();
    let (workspace, cx) = secrets_window(cx, store);
    let modal = fill_certificate_dialog(&workspace, cx);
    let name = cx.read(|cx| modal.read(cx).name.clone());
    let focus_name = |cx: &mut VisualTestContext| {
        let focus = cx.read(|cx| gpui::Focusable::focus_handle(name.read(cx), cx));
        cx.update(|window, cx| window.focus(&focus, cx));
        draw_window(cx);
    };

    for (confirm, question) in [
        (SAVE_BUTTON_SELECTOR, replace_question("shared")),
        (
            REMOVE_BUTTON_SELECTOR,
            remove_question(NetworkSecretKind::CertificatePassphrase, "shared"),
        ),
    ] {
        click(confirm, cx);
        assert!(cx.read(|cx| modal.read(cx).confirming()));
        assert!(
            cx.debug_bounds(question_selector(&question).leak())
                .is_some(),
            "the question names the entry: {question}"
        );
        focus_name(cx);
        type_text(cx, "-other");
        assert_eq!(
            cx.read(|cx| name.read(cx).text()),
            "shared",
            "the name cannot change while the question is asked"
        );
        click(CANCEL_BUTTON_SELECTOR, cx);
        assert!(!cx.read(|cx| modal.read(cx).confirming()));
    }
    focus_name(cx);
    type_text(cx, "-other");
    assert_eq!(
        cx.read(|cx| name.read(cx).text()),
        "shared-other",
        "stepping back unlocks the name"
    );
}

#[gpui::test]
fn test_the_other_dialogs_action_switches_to_it_and_the_same_action_closes_it(
    cx: &mut TestAppContext,
) {
    let store = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = secrets_window(cx, store);

    dispatch(cx, SetProxyPassword);
    dispatch(cx, SetCertificatePassphrase);
    let modal = open_modal(&workspace, cx).expect("the certificate dialog replaces the proxy one");
    assert_eq!(
        cx.read(|cx| modal.read(cx).kind()),
        NetworkSecretKind::CertificatePassphrase
    );

    dispatch(cx, SetCertificatePassphrase);
    assert!(
        open_modal(&workspace, cx).is_none(),
        "the same action again closes the dialog"
    );
}
