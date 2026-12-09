//! The confirm a Save goes through when the request's auth holds a typed-in secret
//! (a Basic password, Bearer token, API key value or another credential field with
//! literal text outside its `{{variable}}` references).
//!
//! Workspace files are shared through Git and hold no secrets (PRD REQ-WSP-06,
//! REQ-VAR-SHARE-02); REQ-VAR-SHARE-03 nudges while the user edits and never blocks the
//! edit. Writing the file is not an edit: it is the moment the secret would leave this
//! machine, so the save stops and asks. Cancel (the default — Escape, a click outside)
//! writes nothing and keeps the draft, value included, dirty in its tab; "Save anyway"
//! writes the file as it is.
//!
//! `Decision:` an explicit "Save anyway" rather than a hard refusal: the value may be a
//! harmless placeholder, and a refusal would keep every other edit of the request from
//! being saved. Moving the value into the keychain behind the user's back would change
//! what a teammate's checkout sends, so the dialog points at secret variables instead.
//!
//! `Decision:` Enter does not confirm: the safe answer must not be one keystroke away
//! from Ctrl-S. The buttons are tab stops Enter and Space activate (`ui::Button`).
//!
//! The dialog is the `ui` [`Modal`] frame in the workspace's modal layer, the
//! [`crate::connect_confirm`] shape.

use api_model::{Auth, Request};
use gpui::{App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, Window, div};
use ui::prelude::*;
use workspace::{ModalView, Workspace};

use crate::auth_tab::has_literal_secret;
use crate::variable_line::credential_texts;

/// Test hook: the dialog.
pub const LITERAL_SECRET_CONFIRM_SELECTOR: &str = "literal-secret-confirm";

/// Test hook: its "Save anyway" button.
pub const LITERAL_SECRET_SAVE_SELECTOR: &str = "literal-secret-confirm-save";

/// Test hook: its Cancel button.
pub const LITERAL_SECRET_CANCEL_SELECTOR: &str = "literal-secret-confirm-cancel";

/// What the toast says when there is no workspace window to ask in: nothing is written.
pub const LITERAL_SECRET_NOT_SAVED_MESSAGE: &str = "Not saved — the request's auth holds a \
     typed-in secret. Replace it with a secret variable such as {{token}}, then save again.";

/// What runs once the user chose "Save anyway".
pub(crate) type SaveAnyway = Box<dyn FnOnce(&mut Window, &mut App)>;

/// Whether `request`'s auth holds a credential typed in literally — the same test the
/// Auth tab's nudge runs.
pub fn has_typed_in_secret(request: &Request) -> bool {
    let auth: &Auth = match request {
        Request::Http(request) => &request.auth,
        Request::GraphQl(request) => &request.auth,
        Request::WebSocket(request) => &request.auth,
        Request::Grpc(request) => &request.auth,
        Request::SocketIo(_) | Request::Unsupported(_) => return false,
    };
    credential_texts(auth)
        .iter()
        .any(|text| has_literal_secret(text))
}

/// Ask before `name` is saved with a typed-in secret; `save` runs on "Save anyway".
/// Without a workspace to ask in, nothing is saved and a toast says why.
pub(crate) fn ask(name: String, save: SaveAnyway, window: &mut Window, cx: &mut App) {
    let Some(workspace) = window.root::<Workspace>().flatten() else {
        crate::save::show_toast(
            window.window_handle(),
            LITERAL_SECRET_NOT_SAVED_MESSAGE,
            Severity::Warning,
            cx,
        );
        return;
    };
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_modal(window, cx, |_window, cx| {
            LiteralSecretConfirm::new(name, save, cx)
        });
    });
}

/// The dialog (module docs).
pub struct LiteralSecretConfirm {
    name: String,
    /// Taken by the one save that runs.
    pending: Option<SaveAnyway>,
    focus_handle: FocusHandle,
}

impl LiteralSecretConfirm {
    fn new(name: String, save: SaveAnyway, cx: &mut Context<Self>) -> Self {
        Self {
            name,
            pending: Some(save),
            focus_handle: cx.focus_handle(),
        }
    }

    /// The dialog's heading.
    pub fn title(&self) -> String {
        format!("Save {} with a typed-in secret?", self.name)
    }

    /// Why it asks, and what to do instead.
    pub fn message(&self) -> &'static str {
        "Its auth holds a secret typed in as text. Saving writes it into the shared \
         workspace file, where everyone with the repository can read it. Use a secret \
         variable such as {{token}} instead: its value stays in your keychain."
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        cx.emit(DismissEvent);
    }

    /// "Save anyway": dismiss, then save — after the dismissal, so the editor gets back
    /// the focus the modal layer hands it.
    fn save_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(save) = self.pending.take() else {
            return;
        };
        cx.emit(DismissEvent);
        window.defer(cx, save);
    }
}

impl Render for LiteralSecretConfirm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(SharedString::new_static(LITERAL_SECRET_CONFIRM_SELECTOR))
            .debug_selector(|| LITERAL_SECRET_CONFIRM_SELECTOR.to_owned())
            .track_focus(&self.focus_handle)
            .child(
                Modal::new(SharedString::from(self.title()))
                    .content(
                        h_flex()
                            .items_start()
                            .gap(DynamicSpacing::Base04.rems(cx))
                            .min_w_0()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(IconSize::Small)
                                    .color(Color::Warning),
                            )
                            .child(
                                div().min_w_0().child(
                                    Label::new(SharedString::new_static(self.message()))
                                        .size(LabelSize::Small),
                                ),
                            ),
                    )
                    .footer(
                        h_flex()
                            .justify_end()
                            .gap(DynamicSpacing::Base04.rems(cx))
                            .child(
                                div()
                                    .debug_selector(|| LITERAL_SECRET_CANCEL_SELECTOR.to_owned())
                                    .child(
                                        Button::new(
                                            "literal-secret-cancel",
                                            SharedString::new_static("Cancel"),
                                        )
                                        .style(ButtonStyle::Filled)
                                        .on_click(
                                            cx.listener(|this, _event, _window, cx| {
                                                this.cancel(cx)
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .debug_selector(|| LITERAL_SECRET_SAVE_SELECTOR.to_owned())
                                    .child(
                                        Button::new(
                                            "literal-secret-save",
                                            SharedString::new_static("Save anyway"),
                                        )
                                        .style(ButtonStyle::Subtle)
                                        .on_click(
                                            cx.listener(|this, _event, window, cx| {
                                                this.save_anyway(window, cx)
                                            }),
                                        ),
                                    ),
                            ),
                    ),
            )
    }
}

impl Focusable for LiteralSecretConfirm {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for LiteralSecretConfirm {}

impl ModalView for LiteralSecretConfirm {}
