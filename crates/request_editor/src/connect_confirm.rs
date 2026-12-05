//! The one confirm dialog every Connect of an unbound tab goes through
//! (`workspace_connect`): before a tab is bound to a workspace it says what
//! that grants — the workspace's variables and secrets, keychain values included, sent
//! to the host the tab's draft names — and which of the draft's settings weaken that
//! send. Connect binds; Cancel, Escape and a click outside bind nothing.
//!
//! `Decision:` the dialog is the `ui` [`Modal`] frame in the workspace's modal layer, the
//! shape of History's "Clear all" confirm: the layer traps focus while it is open, gives
//! it back when it goes and dismisses it on Escape or a click outside. Enter confirms
//! while the dialog itself has focus (where it opens); once Tab has moved focus to a
//! button, Enter and Space activate that button.
//!
//! `Decision:` the workspace name and host come from untrusted files and drafts: they
//! are shown as plain text through [`plain_text`](crate::workspace_connect::plain_text)
//! (the wire already passes the name through it), never as markup.

use gpui::{
    App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Window, div,
};
use ui::prelude::*;
use workspace::{ModalView, Workspace};

use crate::workspace_connect::{ConnectGrant, ConnectHandler, NOTHING_CONNECTED_MESSAGE};

/// Test hook: the dialog.
pub const CONNECT_CONFIRM_SELECTOR: &str = "workspace-connect-confirm";

/// Test hook: its Connect button.
pub const CONNECT_CONFIRM_CONNECT_SELECTOR: &str = "workspace-connect-confirm-connect";

/// Test hook: its Cancel button.
pub const CONNECT_CONFIRM_CANCEL_SELECTOR: &str = "workspace-connect-confirm-cancel";

/// What the toast says when there is no workspace window to ask in.
const NO_DIALOG_MESSAGE: &str = "This tab can only be connected from a workspace window";

/// What runs once a confirmed Connect bound the tab.
pub(crate) type AfterConnect = Box<dyn FnOnce(&mut Window, &mut App)>;

/// One Connect waiting for the user's answer.
pub(crate) struct ConnectRequest {
    pub(crate) workspace: String,
    pub(crate) grant: ConnectGrant,
    pub(crate) connect: ConnectHandler,
    pub(crate) then: AfterConnect,
}

/// Open the dialog for `request` over the window's workspace.
pub(crate) fn open(request: ConnectRequest, window: &mut Window, cx: &mut App) {
    let Some(workspace) = window.root::<Workspace>().flatten() else {
        crate::save::show_toast(
            window.window_handle(),
            NO_DIALOG_MESSAGE,
            Severity::Error,
            cx,
        );
        return;
    };
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_modal(window, cx, |_window, cx| ConnectConfirm::new(request, cx));
    });
}

/// The dialog (module docs).
pub struct ConnectConfirm {
    workspace: String,
    grant: ConnectGrant,
    /// Taken by the one Connect that runs.
    pending: Option<(ConnectHandler, AfterConnect)>,
    focus_handle: FocusHandle,
}

impl ConnectConfirm {
    fn new(request: ConnectRequest, cx: &mut Context<Self>) -> Self {
        Self {
            workspace: request.workspace,
            grant: request.grant,
            pending: Some((request.connect, request.then)),
            focus_handle: cx.focus_handle(),
        }
    }

    /// The dialog's heading.
    pub fn title(&self) -> String {
        format!("Connect this tab to {}?", self.workspace)
    }

    /// What connecting grants, in one sentence.
    pub fn message(&self) -> String {
        format!(
            "Its variables and secrets, including keychain values, will be sent to {}.",
            self.grant.destination
        )
    }

    /// The draft's risky settings, one sentence each.
    pub fn warnings(&self) -> &[String] {
        &self.grant.warnings
    }

    /// Cancel: bind nothing.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        cx.emit(DismissEvent);
    }

    /// Connect: dismiss, then bind and run what follows — after the dismissal, so
    /// what follows (an editor opening) keeps the focus the modal layer hands back.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((connect, then)) = self.pending.take() else {
            return;
        };
        cx.emit(DismissEvent);
        window.defer(cx, move |window, cx| {
            if connect(cx) {
                then(window, cx);
            } else {
                crate::save::show_toast(
                    window.window_handle(),
                    NOTHING_CONNECTED_MESSAGE,
                    Severity::Warning,
                    cx,
                );
            }
        });
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if event.keystroke.key == "enter"
            && !modifiers.modified()
            && self.focus_handle.is_focused(window)
        {
            self.confirm(window, cx);
            cx.stop_propagation();
        }
    }
}

impl Render for ConnectConfirm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let warnings = self.grant.warnings.iter().map(|warning| {
            h_flex()
                .gap(DynamicSpacing::Base04.rems(cx))
                .min_w_0()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(IconSize::Small)
                        .color(Color::Warning),
                )
                .child(
                    Label::new(SharedString::from(warning.clone()))
                        .size(LabelSize::Small)
                        .color(Color::Warning),
                )
        });
        div()
            .id(SharedString::new_static(CONNECT_CONFIRM_SELECTOR))
            .debug_selector(|| CONNECT_CONFIRM_SELECTOR.to_owned())
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                Modal::new(SharedString::from(self.title()))
                    .content(
                        v_flex()
                            .gap(DynamicSpacing::Base06.rems(cx))
                            .min_w_0()
                            .child(
                                Label::new(SharedString::from(self.message()))
                                    .size(LabelSize::Small),
                            )
                            .children(warnings),
                    )
                    .footer(
                        h_flex()
                            .justify_end()
                            .gap(DynamicSpacing::Base04.rems(cx))
                            // Labelled text buttons, each a tab stop Enter and Space
                            // activate (`ui::Button`).
                            .child(
                                div()
                                    .debug_selector(|| CONNECT_CONFIRM_CANCEL_SELECTOR.to_owned())
                                    .child(
                                        Button::new(
                                            "workspace-connect-cancel",
                                            SharedString::new_static("Cancel"),
                                        )
                                        .style(ButtonStyle::Subtle)
                                        .on_click(
                                            cx.listener(|this, _event, _window, cx| {
                                                this.cancel(cx)
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .debug_selector(|| CONNECT_CONFIRM_CONNECT_SELECTOR.to_owned())
                                    .child(
                                        Button::new(
                                            "workspace-connect-confirm",
                                            SharedString::new_static("Connect"),
                                        )
                                        .style(ButtonStyle::Filled)
                                        .on_click(
                                            cx.listener(|this, _event, window, cx| {
                                                this.confirm(window, cx)
                                            }),
                                        ),
                                    ),
                            ),
                    ),
            )
    }
}

impl Focusable for ConnectConfirm {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for ConnectConfirm {}

impl ModalView for ConnectConfirm {}
