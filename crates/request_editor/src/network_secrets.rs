//! The network settings' secrets from the command palette (PRD REQ-HTTP-10, REQ-HTTP-11):
//! `request::SetProxyPassword` and `request::SetCertificatePassphrase` each open a dialog
//! with a masked field that writes the value to the keychain, or removes it.
//!
//! The keychain key is the engine's own — [`network_secret_key`] over the
//! [`SecretRef`] name the network settings give the secret (`network.proxy.auth_secret`,
//! a PFX certificate's `passphrase_secret`) — so what the dialog writes is exactly what
//! the proxy transport and the certificate loader read.
//!
//! A typed value lives in its field until Save, Cancel or close: Save reads it once,
//! empties every field and moves the value into the background write, so no view field
//! holds it after the write is on its way; Cancel and Escape empty the fields as the
//! dialog goes. The value is never logged and never part of a message: the toasts name
//! the secret, never its value, and a [`SecretError`] carries no value either.
//!
//! `Decision:` the dialog asks for the keychain entry's name. The `settings` crate does
//! not model the `network` section yet, so the dialog cannot read the name the
//! settings configure; it asks for that configured [`SecretRef`] name instead, and its
//! hint says where the name lives in the settings.
//!
//! `Decision:` proxy credentials are always written as `username:password`, with an
//! empty username when there is none. The engine splits at the first `:`, so a bare
//! password that itself contains `:` would otherwise be read as a username and a
//! shorter password; a username containing `:` is refused for the same reason.
//!
//! `Decision:` both actions live in the `request` namespace: they configure how requests
//! reach the network, and `pustman_actions`' namespace list is pinned by its tests.
//!
//! `Decision:` the store is the OS keychain ([`KeyringStore`]) unless the app or a test
//! installs another through [`install_inputs`]. The keychain is the one place these
//! secrets may live (AGENTS.md › Security), so no "not wired" state exists to report.
//!
//! `Decision:` "Remove…" shows only while the named entry exists (board 26:1228). The
//! check is a keychain read on a background task each time the name changes; the value
//! it returns is dropped there and then — only "exists" crosses back, and it never
//! reaches a field.
//!
//! `Decision:` the masked field's Show/Hide toggle (board 26:2357) swaps between two
//! inputs, a masked one and a clear one, moving the text across and emptying the other,
//! so the value lives in one field at a time.
//!
//! `Decision:` removing a stored secret is destructive — sends through the proxy, or
//! with that certificate, fail until it is set again — so "Remove…" asks once more in
//! the dialog before it deletes.
//!
//! `Decision:` proxy credentials and certificate passphrases share one keychain
//! namespace, because the settings name both with a plain [`SecretRef`] and the engine
//! reads both through [`network_secret_key`]. Saving over an entry that exists could
//! therefore replace the other kind's secret, so Save asks once more before it replaces
//! one. Both questions name the entry, and the name is locked while either is asked, so
//! the answer always applies to the entry the question named.
//!
//! `Decision:` running the other dialog's action while one is open switches to it;
//! running the same action again closes it, as every toggled modal does.

use std::sync::Arc;

use api_model::SecretRef;
use gpui::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Global,
    KeyDownEvent, SharedString, Subscription, Task, WeakEntity, Window, div,
    prelude::FluentBuilder,
};
use http_engine::proxy::network_secret_key;
use pustman_actions::request::{SetCertificatePassphrase, SetProxyPassword};
use secrets::{KeyringStore, SecretError, SecretKey, SecretStore, SecretValue};
use text_input::{TextInput, TextInputEvent};
use ui::components::form_field::{FormField, cycle_focus};
use ui::prelude::*;
use workspace::{ModalView, Workspace};

/// The dialog's width in pixels at the default scale: the design reference's dialog width,
/// inside [`Modal`]'s own cap (the New Workspace form's width).
const FORM_WIDTH_PX: f32 = 480.;

/// Test hook: the Save button.
pub(crate) const SAVE_BUTTON_SELECTOR: &str = "network-secret-save";

/// Test hook: the Cancel button.
pub(crate) const CANCEL_BUTTON_SELECTOR: &str = "network-secret-cancel";

/// Test hook: the Remove button (and the confirm step's Remove).
pub(crate) const REMOVE_BUTTON_SELECTOR: &str = "network-secret-remove";

/// Test hook: the masked field's Show/Hide toggle.
pub(crate) const REVEAL_BUTTON_SELECTOR: &str = "network-secret-reveal";

/// The keychain the dialogs write to, when not the OS keychain.
#[derive(Clone)]
pub struct NetworkSecretsInputs {
    /// Where the dialogs write and remove the secrets.
    pub secret_store: Arc<dyn SecretStore>,
}

impl Global for NetworkSecretsInputs {}

/// Install the store the next dialog writes to.
pub fn install_inputs(cx: &mut App, inputs: NetworkSecretsInputs) {
    cx.set_global(inputs);
}

/// Wire `request::SetProxyPassword` and `request::SetCertificatePassphrase`.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &SetProxyPassword, cx| {
        open_dialog(NetworkSecretKind::ProxyCredentials, cx);
    });
    cx.on_action(|_: &SetCertificatePassphrase, cx| {
        open_dialog(NetworkSecretKind::CertificatePassphrase, cx);
    });
}

/// Which network secret a dialog sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkSecretKind {
    /// A manual proxy's username and password (`network.proxy.auth_secret`).
    ProxyCredentials,
    /// A PFX client certificate's passphrase (its `passphrase_secret`).
    CertificatePassphrase,
}

impl NetworkSecretKind {
    /// The dialog's heading.
    fn title(self) -> &'static str {
        match self {
            NetworkSecretKind::ProxyCredentials => "Set proxy password",
            NetworkSecretKind::CertificatePassphrase => "Set certificate passphrase",
        }
    }

    /// How messages name the secret.
    fn noun(self) -> &'static str {
        match self {
            NetworkSecretKind::ProxyCredentials => "proxy credentials",
            NetworkSecretKind::CertificatePassphrase => "certificate passphrase",
        }
    }

    /// The masked field's caption.
    fn value_label(self) -> &'static str {
        match self {
            NetworkSecretKind::ProxyCredentials => "Password",
            NetworkSecretKind::CertificatePassphrase => "Passphrase",
        }
    }

    /// Where the settings name this secret — the name field's hint.
    fn name_hint(self) -> &'static str {
        match self {
            NetworkSecretKind::ProxyCredentials => {
                "The auth_secret name under network.proxy in your settings."
            }
            NetworkSecretKind::CertificatePassphrase => {
                "The passphrase_secret name of the certificate under network.client_certificates."
            }
        }
    }
}

/// The success toast: names the secret, never its value.
pub(crate) fn saved_message(kind: NetworkSecretKind, name: &str) -> String {
    format!("Saved {} \"{name}\" to the keychain.", kind.noun())
}

/// The question "Remove…" asks before it deletes the named entry.
pub(crate) fn remove_question(kind: NetworkSecretKind, name: &str) -> String {
    format!(
        "Remove the saved {} \"{name}\"? Sends that need it fail until it is set again.",
        kind.value_label().to_lowercase()
    )
}

/// Test hook: the footer's question, by its text.
pub(crate) fn question_selector(question: &str) -> String {
    format!("network-secret-question:{question}")
}

/// The question Save asks before it replaces an entry that exists: proxy credentials and
/// certificate passphrases share names, so the entry may hold the other kind's secret.
pub(crate) fn replace_question(name: &str) -> String {
    format!(
        "Replace the saved entry \"{name}\"? Proxy credentials and certificate passphrases share these names, so another setting may use it."
    )
}

/// The removal toast.
fn removed_message(kind: NetworkSecretKind, name: &str) -> String {
    format!("Removed {} \"{name}\" from the keychain.", kind.noun())
}

/// The failure toast. A [`SecretError`] names the entry and the keychain's reason only.
fn failure_message(
    kind: NetworkSecretKind,
    name: &str,
    removing: bool,
    error: &SecretError,
) -> String {
    let verb = if removing { "remove" } else { "save" };
    format!(
        "Could not {verb} {} \"{name}\": {error}. Check that the keychain is unlocked and try again.",
        kind.noun()
    )
}

/// Open the `kind` dialog over the active window's workspace. The dispatch happens
/// inside the window's own update, so the open is deferred (the quick-look's shape).
fn open_dialog(kind: NetworkSecretKind, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    let store = cx
        .try_global::<NetworkSecretsInputs>()
        .map(|inputs| Arc::clone(&inputs.secret_store))
        .unwrap_or_else(|| Arc::new(KeyringStore::new()));
    cx.defer(move |cx| {
        if window_handle
            .update(cx, |root, window, cx| {
                let Ok(workspace) = root.downcast::<Workspace>() else {
                    return;
                };
                let weak = workspace.downgrade();
                workspace.update(cx, |workspace, cx| {
                    let open_kind = workspace
                        .modal_layer()
                        .active_modal::<NetworkSecretModal>()
                        .map(|modal| modal.read(cx).kind());
                    if open_kind.is_some_and(|open| open != kind) {
                        // The other dialog is open: close it so the toggle below opens
                        // this one instead of closing that one.
                        workspace.dismiss_modal(window, cx);
                    }
                    workspace.toggle_modal(window, cx, |window, cx| {
                        NetworkSecretModal::new(kind, store, weak, window, cx)
                    });
                });
            })
            .is_err()
        {
            // Handled: the window closed between the keystroke and this callback; there
            // is no workspace left to open the dialog over.
        }
    });
}

/// What a field of the dialog says is wrong, shown under it until it is edited.
#[derive(Default)]
struct FieldErrors {
    name: Option<SharedString>,
    username: Option<SharedString>,
    value: Option<SharedString>,
}

/// The dialog that sets or removes one network secret.
pub struct NetworkSecretModal {
    kind: NetworkSecretKind,
    store: Arc<dyn SecretStore>,
    workspace: WeakEntity<Workspace>,
    /// The keychain entry's name — the settings' [`SecretRef`] name.
    name: Entity<TextInput>,
    /// The proxy's username (proxy credentials only). Part of the keychain value, so it
    /// is emptied with the password.
    username: Option<Entity<TextInput>>,
    /// The masked password or passphrase.
    value: Entity<TextInput>,
    /// The same field in clear, shown while "Show" is on (module docs).
    value_clear: Entity<TextInput>,
    /// "Show" is on: `value_clear` holds the text and `value` is empty.
    revealed: bool,
    /// The named keychain entry exists, so "Remove…" is offered.
    saved: bool,
    /// The running existence check for the current name; replacing it drops the old one.
    saved_check: Option<Task<()>>,
    reveal_focus: FocusHandle,
    errors: FieldErrors,
    /// "Remove…" was pressed: the footer asks to confirm.
    confirming_remove: bool,
    /// Save was pressed over an entry that exists: the footer asks before replacing it.
    confirming_replace: bool,
    cancel_focus: FocusHandle,
    remove_focus: FocusHandle,
    save_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl NetworkSecretModal {
    fn new(
        kind: NetworkSecretKind,
        store: Arc<dyn SecretStore>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = make_input(window, cx, "e.g. corp-proxy", false);
        let username = (kind == NetworkSecretKind::ProxyCredentials)
            .then(|| make_input(window, cx, "Optional", false));
        let value = make_input(window, cx, "", true);
        let value_clear = make_input(window, cx, "", false);
        let mut subscriptions = vec![
            cx.subscribe_in(&name, window, |modal, _input, event, window, cx| {
                modal.on_field_event(*event, Field::Name, window, cx);
            }),
            cx.subscribe_in(&value, window, |modal, _input, event, window, cx| {
                modal.on_field_event(*event, Field::Value, window, cx);
            }),
            cx.subscribe_in(&value_clear, window, |modal, _input, event, window, cx| {
                modal.on_field_event(*event, Field::Value, window, cx);
            }),
            // Escape and a click outside drop the dialog without a Cancel: the fields
            // are emptied as it goes all the same.
            cx.on_release(|modal, cx| modal.clear_fields(cx)),
        ];
        if let Some(username) = &username {
            subscriptions.push(cx.subscribe_in(
                username,
                window,
                |modal, _input, event, window, cx| {
                    modal.on_field_event(*event, Field::Username, window, cx);
                },
            ));
        }
        Self {
            kind,
            store,
            workspace,
            name,
            username,
            value,
            value_clear,
            revealed: false,
            saved: false,
            saved_check: None,
            reveal_focus: cx.focus_handle(),
            errors: FieldErrors::default(),
            confirming_remove: false,
            confirming_replace: false,
            cancel_focus: cx.focus_handle(),
            remove_focus: cx.focus_handle(),
            save_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// Which secret this dialog sets.
    pub fn kind(&self) -> NetworkSecretKind {
        self.kind
    }

    /// The password or passphrase field on screen — how tests type into it and read it
    /// back.
    #[cfg(test)]
    pub(crate) fn value_input(&self) -> &Entity<TextInput> {
        self.shown_value()
    }

    /// Whether the named entry exists in the keychain ("Remove…" is offered).
    #[cfg(test)]
    pub(crate) fn has_saved_value(&self) -> bool {
        self.saved
    }

    /// The value field on screen: masked, or clear while "Show" is on.
    fn shown_value(&self) -> &Entity<TextInput> {
        if self.revealed {
            &self.value_clear
        } else {
            &self.value
        }
    }

    /// Show or hide the value: move the text into the other field and empty this one.
    fn set_revealed(&mut self, revealed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.revealed == revealed {
            return;
        }
        let text = self.shown_value().read(cx).text();
        self.shown_value()
            .update(cx, |input, cx| input.set_text("", cx));
        self.revealed = revealed;
        self.shown_value()
            .update(cx, |input, cx| input.set_text(&text, cx));
        cx.notify();
        if self.value.read(cx).focus_handle(cx).is_focused(window)
            || self
                .value_clear
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            let focus = self.shown_value().read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    /// Look up whether the named entry exists, off the foreground (module docs).
    fn check_saved(&mut self, cx: &mut Context<Self>) {
        let Ok((_, key)) = self.key(cx) else {
            self.saved_check = None;
            if std::mem::take(&mut self.saved) {
                self.end_confirm(cx);
            }
            return;
        };
        let store = Arc::clone(&self.store);
        self.saved_check = Some(cx.spawn(async move |modal, cx| {
            let exists = cx
                .background_spawn(async move { store.get(&key).is_ok() })
                .await;
            if modal
                .update(cx, |modal, cx| {
                    if modal.saved != exists {
                        modal.saved = exists;
                        if !exists {
                            modal.end_confirm(cx);
                        }
                        cx.notify();
                    }
                })
                .is_err()
            {
                // Handled: the dialog closed before the keychain answered.
            }
        }));
    }

    /// An edit clears that field's note; Enter in any field saves.
    fn on_field_event(
        &mut self,
        event: TextInputEvent,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed => {
                if matches!(field, Field::Name) {
                    self.check_saved(cx);
                }
                let slot = match field {
                    Field::Name => &mut self.errors.name,
                    Field::Username => &mut self.errors.username,
                    Field::Value => &mut self.errors.value,
                };
                if slot.take().is_some() {
                    cx.notify();
                }
            }
            TextInputEvent::Submitted => self.save(window, cx),
        }
    }

    /// Whether the footer is asking to confirm a removal or a replacement.
    fn confirming(&self) -> bool {
        self.confirming_remove || self.confirming_replace
    }

    /// Ask the footer's question: lock the name, so the answer applies to the entry the
    /// question names (module docs).
    fn begin_confirm(&mut self, replace: bool, cx: &mut Context<Self>) {
        self.confirming_remove = !replace;
        self.confirming_replace = replace;
        self.name
            .update(cx, |input, cx| input.set_read_only(true, cx));
        cx.notify();
    }

    /// Step back from the footer's question and unlock the name.
    fn end_confirm(&mut self, cx: &mut Context<Self>) {
        self.confirming_remove = false;
        self.confirming_replace = false;
        self.name
            .update(cx, |input, cx| input.set_read_only(false, cx));
        cx.notify();
    }

    /// The keychain key the name field names, or the note to show under it.
    fn key(&self, cx: &App) -> Result<(String, SecretKey), SharedString> {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            return Err(SharedString::new_static(
                "Enter the name your settings give this secret.",
            ));
        }
        network_secret_key(&SecretRef::new(name.clone()))
            .map(|key| (name, key))
            .map_err(|_| SharedString::new_static("This name cannot be a keychain entry."))
    }

    /// Save: check the fields, ask before replacing an entry that exists (module docs),
    /// then take the value out of the fields, empty them, write it on a background task,
    /// and close.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.key(cx);
        let username = self.username.as_ref().map(|input| input.read(cx).text());
        let value_empty = self.shown_value().read(cx).text().is_empty();
        self.errors = FieldErrors {
            name: key.as_ref().err().cloned(),
            username: username
                .as_deref()
                .is_some_and(|username| username.contains(':'))
                .then(|| SharedString::new_static("A username cannot contain \":\".")),
            value: value_empty.then(|| {
                SharedString::from(format!(
                    "Enter the {}.",
                    self.kind.value_label().to_lowercase()
                ))
            }),
        };
        let Ok((name, key)) = key else {
            cx.notify();
            return;
        };
        if self.errors.username.is_some() || self.errors.value.is_some() {
            cx.notify();
            return;
        }
        if self.saved && !self.confirming_replace {
            self.begin_confirm(true, cx);
            window.focus(&self.save_focus, cx);
            return;
        }
        let typed = self.shown_value().read(cx).text();
        let value = match username {
            Some(username) => SecretValue::new(format!("{username}:{typed}")),
            None => SecretValue::new(typed),
        };
        self.clear_fields(cx);
        let store = Arc::clone(&self.store);
        self.run(name, false, cx, move || store.set(&key, &value));
        cx.emit(DismissEvent);
    }

    /// "Remove…": ask before deleting (module docs).
    fn ask_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(note) = self.key(cx) {
            self.errors.name = Some(note);
            cx.notify();
            return;
        }
        self.begin_confirm(false, cx);
        window.focus(&self.remove_focus, cx);
    }

    /// The confirm step's Remove: delete the entry on a background task, and close.
    fn remove(&mut self, cx: &mut Context<Self>) {
        let (name, key) = match self.key(cx) {
            Ok(found) => found,
            Err(note) => {
                self.errors.name = Some(note);
                self.end_confirm(cx);
                return;
            }
        };
        self.clear_fields(cx);
        let store = Arc::clone(&self.store);
        self.run(name, true, cx, move || store.delete(&key));
        cx.emit(DismissEvent);
    }

    /// Cancel: empty the fields and close without writing.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.confirming() {
            self.end_confirm(cx);
            return;
        }
        self.clear_fields(cx);
        cx.emit(DismissEvent);
    }

    /// Empty the fields that make up the keychain value.
    fn clear_fields(&mut self, cx: &mut App) {
        for input in self.username.iter().chain([&self.value, &self.value_clear]) {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
    }

    /// Run one keychain write off the foreground and report it as a toast. Detached,
    /// not stored: the dialog closes as the write starts, and dropping the task would
    /// cancel it; the task carries its own report.
    fn run(
        &self,
        name: String,
        removing: bool,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<(), SecretError> + Send + 'static,
    ) {
        let kind = self.kind;
        let workspace = self.workspace.clone();
        cx.spawn(async move |_modal, cx| {
            let outcome = cx.background_spawn(async move { work() }).await;
            let (message, level) = match outcome {
                Ok(()) if removing => (removed_message(kind, &name), Severity::Success),
                Ok(()) => (saved_message(kind, &name), Severity::Success),
                Err(error) => (
                    failure_message(kind, &name, removing, &error),
                    Severity::Error,
                ),
            };
            if workspace
                .update(cx, |workspace, cx| {
                    workspace.show_toast(message, level, None, cx);
                })
                .is_err()
            {
                // Handled: the window closed before the keychain answered; there is no
                // one left to tell.
            }
        })
        .detach();
    }

    /// The tab stops, in order: the fields, then the footer's buttons.
    fn tab_order(&self, cx: &App) -> Vec<FocusHandle> {
        let mut order = vec![self.name.read(cx).focus_handle(cx)];
        if let Some(username) = &self.username {
            order.push(username.read(cx).focus_handle(cx));
        }
        order.push(self.shown_value().read(cx).focus_handle(cx));
        order.push(self.reveal_focus.clone());
        if self.saved && !self.confirming() {
            order.push(self.remove_focus.clone());
        }
        order.push(self.cancel_focus.clone());
        if self.confirming_remove {
            order.push(self.remove_focus.clone());
        } else {
            order.push(self.save_focus.clone());
        }
        order
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.tab_order(cx);
        if cycle_focus(&order, event, window, cx) {
            cx.stop_propagation();
        }
    }

    /// The footer: "Remove…" at the start while an entry exists, Cancel and Save at the
    /// end; after "Remove…", the confirm question with "Keep it" and Remove (boards
    /// 26:1228, 26:1797).
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let remove_button = |label: &'static str, cx: &mut Context<Self>| {
            div()
                .debug_selector(|| REMOVE_BUTTON_SELECTOR.to_owned())
                .child(
                    Button::new("network-secret-remove", label)
                        .style(ButtonStyle::Tinted(TintColor::Error))
                        .size(ButtonSize::Medium)
                        .start_icon(Icon::new(IconName::Trash))
                        .focus_handle(self.remove_focus.clone())
                        .tooltip(Tooltip::text("Delete this secret from the keychain"))
                        .on_click(cx.listener(|modal, _event, window, cx| {
                            if modal.confirming_remove {
                                modal.remove(cx);
                            } else {
                                modal.ask_remove(window, cx);
                            }
                        })),
                )
        };
        let cancel_label = if self.confirming() {
            "Keep it"
        } else {
            "Cancel"
        };
        let cancel_button = div()
            .debug_selector(|| CANCEL_BUTTON_SELECTOR.to_owned())
            .child(
                Button::new("network-secret-cancel", cancel_label)
                    .style(ButtonStyle::Outlined)
                    .size(ButtonSize::Medium)
                    .focus_handle(self.cancel_focus.clone())
                    .on_click(cx.listener(|modal, _event, _window, cx| modal.cancel(cx))),
            );
        let footer = h_flex()
            .w_full()
            .items_center()
            .gap(DynamicSpacing::Base08.rems(cx));
        let save_button = |label: &'static str, cx: &mut Context<Self>| {
            div()
                .debug_selector(|| SAVE_BUTTON_SELECTOR.to_owned())
                .child(
                    Button::new("network-secret-save", label)
                        .style(ButtonStyle::Filled)
                        .size(ButtonSize::Medium)
                        .focus_handle(self.save_focus.clone())
                        .on_click(cx.listener(|modal, _event, window, cx| modal.save(window, cx))),
                )
        };
        if self.confirming() {
            let name = self.name.read(cx).text();
            let name = name.trim();
            let (question, color) = if self.confirming_remove {
                (remove_question(self.kind, name), Color::Error)
            } else {
                (replace_question(name), Color::Warning)
            };
            let confirm = if self.confirming_remove {
                remove_button("Remove", cx).into_any_element()
            } else {
                save_button("Replace", cx).into_any_element()
            };
            return footer
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .debug_selector({
                            let selector = question_selector(&question);
                            move || selector
                        })
                        .child(
                            Label::new(SharedString::from(question))
                                .size(LabelSize::Small)
                                .color(color),
                        ),
                )
                .child(cancel_button)
                .child(confirm)
                .into_any_element();
        }
        footer
            .when(self.saved, |footer| {
                footer.child(remove_button("Remove…", cx))
            })
            .child(div().flex_1())
            .child(cancel_button)
            .child(save_button("Save", cx))
            .into_any_element()
    }
}

/// The dialog's fields, for routing their events.
#[derive(Clone, Copy)]
enum Field {
    Name,
    Username,
    Value,
}

impl Render for NetworkSecretModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name_field = FormField::new("network-secret-name", "Keychain entry name")
            .focus_handle(self.name.focus_handle(cx))
            .content(self.name.clone())
            .map(|field| match self.errors.name.clone() {
                Some(error) => field.error(error),
                None => field.hint(self.kind.name_hint()),
            });
        let username_field = self.username.clone().map(|username| {
            FormField::new("network-secret-username", "Username")
                .focus_handle(username.focus_handle(cx))
                .content(username)
                .map(|field| match self.errors.username.clone() {
                    Some(error) => field.error(error),
                    None => field.hint("Leave empty when the proxy asks for a password only."),
                })
        });
        let (reveal_icon, reveal_verb) = if self.revealed {
            (IconName::EyeOff, "Hide")
        } else {
            (IconName::Eye, "Show")
        };
        let value_field = FormField::new("network-secret-value", self.kind.value_label())
            .focus_handle(self.shown_value().focus_handle(cx))
            .content(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .child(div().flex_1().min_w_0().child(self.shown_value().clone()))
                    .child(
                        div()
                            .flex_none()
                            .debug_selector(|| REVEAL_BUTTON_SELECTOR.to_owned())
                            .child(
                                IconButton::new(
                                    "network-secret-reveal",
                                    reveal_icon,
                                    Tooltip::text(reveal_verb),
                                )
                                .size(ButtonSize::Default)
                                .focus_handle(self.reveal_focus.clone())
                                .on_click(cx.listener(
                                    |modal, _event, window, cx| {
                                        modal.set_revealed(!modal.revealed, window, cx);
                                    },
                                )),
                            ),
                    ),
            )
            .map(|field| match self.errors.value.clone() {
                Some(error) => field.error(error),
                None => field.hint("Stored in the OS keychain, never in the settings file."),
            });
        let body = v_flex()
            .w_full()
            .min_w_0()
            .gap(DynamicSpacing::Base08.rems(cx))
            .child(name_field)
            .children(username_field)
            .child(value_field);
        let footer = self.render_footer(cx);
        div()
            .id("network-secret-dialog")
            .w(px_to_rems(FORM_WIDTH_PX))
            .max_w_full()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                Modal::new(SharedString::new_static(self.kind.title()))
                    .content(body)
                    .footer(footer),
            )
    }
}

impl Focusable for NetworkSecretModal {
    /// The name field has focus when the dialog opens.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl EventEmitter<DismissEvent> for NetworkSecretModal {}

impl ModalView for NetworkSecretModal {}

/// One tab-reachable field of the dialog; `masked` paints one mask per character.
fn make_input(
    window: &mut Window,
    cx: &mut Context<NetworkSecretModal>,
    placeholder: &'static str,
    masked: bool,
) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        // Names and values are content, drawn in the content font (boards 26:418 ff.).
        let input = TextInput::new(window, cx)
            .with_placeholder(SharedString::new_static(placeholder))
            .with_content_font()
            // The FormField box draws the focus border (board 26:418).
            .without_focus_ring();
        if masked { input.with_masked() } else { input }
    });
    // `text_input`'s handle defaults to not being a tab stop; every field belongs in
    // the tab order (keyboard-first).
    let focus_handle = input.read(cx).focus_handle(cx);
    focus_handle.tab_stop(true);
    input
}

#[cfg(test)]
#[path = "network_secrets_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "network_secrets_board_tests.rs"]
mod board_tests;

#[cfg(test)]
#[path = "network_secrets_confirm_tests.rs"]
mod confirm_tests;

#[cfg(test)]
#[path = "network_secrets_outcome_tests.rs"]
mod outcome_tests;
