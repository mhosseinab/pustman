//! The error panel (REQ-RESP-08, PRD §8.6): a failed send is not an empty response — it
//! says what kind of failure it was, what happened and what the user can do about it.
//!
//! The panel speaks with [`TransportError`]'s own words — [`TransportError::user_message`]
//! and [`TransportError::suggested_fix`] — and titles the callout with the failure's
//! human name ("Invalid URL", "TLS error"), never the enum variant the code uses. The
//! "Open in Console" link appears only while `console::Focus` can be dispatched: the
//! Console is a later change, so today there is no link at all — never a stub. An
//! `UnresolvedSecret` additionally carries [`SetSecretRow`] under its fix: one "Set
//! <name>" button per missing secret, and Resend once they are set (PRD §8.6,
//! [`crate::set_secret`]).

use http_engine::TransportError;
use ui::prelude::*;

use crate::child_id;
use crate::set_secret::{FailedSend, SetSecretRow, display_name};

/// The action the "Open in Console" link dispatches. Nothing registers it until the
/// Console exists, so the link's visibility is asked of the action registry every frame.
const CONSOLE_FOCUS_ACTION: &str = "console::Focus";

/// The debug key the panel's type label renders under — the test hook that lets
/// `VisualTestContext::debug_bounds` prove the panel is on screen (the `toast.rs`
/// pattern). It is anchored to the label and keyed by the error's kind — the
/// `TransportError` variant name, the panel's stable identity — while the label shows
/// the human title, which is a display choice that may be reworded.
pub fn error_kind_selector(kind: &str) -> String {
    format!("error-panel-kind-{kind}")
}

/// The debug key the panel's message renders under (see [`error_kind_selector`]),
/// derived from the message text as rendered.
pub fn error_message_selector(message: &str) -> String {
    format!("error-panel-message-{message}")
}

/// The debug key the callout title renders under (see [`error_kind_selector`]), derived
/// from the rendered title text — so finding it proves what the callout names the
/// failure, not merely that some label is there (the [`error_message_selector`] shape).
pub fn error_title_selector(title: &str) -> String {
    format!("error-panel-title-{title}")
}

/// The debug key the panel's suggested-fix line renders under (see
/// [`error_kind_selector`]). Test-facing: it takes the error's bare suggested fix and
/// derives the key from the label text that fix renders as — [`ErrorPanel::render`]
/// keys the line from that same rendered string ([`fix_label_selector`]), so the key
/// always names the wording on screen.
#[cfg(test)]
pub fn error_fix_selector(suggested_fix: &str) -> String {
    fix_label_selector(&suggested_fix_label(suggested_fix))
}

/// The suggested-fix line's rendered text: the one composition the label and its debug
/// key share, so the two cannot drift apart.
fn suggested_fix_label(suggested_fix: &str) -> String {
    format!("Suggested fix: {suggested_fix}")
}

/// The debug key for a rendered suggested-fix label — [`suggested_fix_label`]'s output
/// (see [`error_fix_selector`]). Derived from the label text itself, so rewording the
/// label changes the key and turns a stale test red instead of green.
fn fix_label_selector(label: &str) -> String {
    format!("error-panel-fix-{label}")
}

/// The debug key the "Open in Console" link renders under while it is shown
/// (see [`error_kind_selector`]).
pub const OPEN_CONSOLE_SELECTOR: &str = "error-panel-open-console";

/// One failed send on screen: its type, message and suggested fix, tinted by severity.
#[derive(Clone, Debug, IntoElement)]
pub struct ErrorPanel {
    id: ElementId,
    /// The error's kind — the `TransportError` variant name — as the panel's stable
    /// identity in [`error_kind_selector`]. Never rendered: the callout shows [`Self::title`].
    kind: &'static str,
    /// The human name for that kind, shown as the callout title.
    title: SharedString,
    message: SharedString,
    suggested_fix: SharedString,
    severity: Severity,
    /// The `UnresolvedSecret` panel's own remedy (module docs): a "Set <name>" button
    /// per missing name. `None` on every other kind of failure.
    set_secret: Option<SetSecretRow>,
}

impl ErrorPanel {
    /// Bind the panel to the send it failed with: its Resend answers are
    /// checked against that send, captured at panel-build time — never re-read from the
    /// wire, whose inputs may name another tab's failure by now.
    pub fn with_failed_send(mut self, failed_send: Option<FailedSend>) -> Self {
        self.set_secret = self.set_secret.map(|row| row.with_failed_send(failed_send));
        self
    }
}

impl ErrorPanel {
    /// The panel for `error`, identified like every interactive component — by the
    /// caller's stable id, so two viewers in one frame never share element ids. The
    /// texts are computed here, never in `render`.
    pub fn new(id: impl Into<ElementId>, error: &TransportError) -> Self {
        let id = id.into();
        let set_secret = match error {
            TransportError::UnresolvedSecret { names } => Some(SetSecretRow::new(
                child_id(&id, "set-secret"),
                names.clone(),
            )),
            _ => None,
        };
        Self {
            id,
            kind: error_kind(error),
            title: error_title(error).into(),
            message: display_name(&error.user_message()).into(),
            suggested_fix: error.suggested_fix().into(),
            severity: severity(error),
            set_secret,
        }
    }

    /// The icon that goes with the severity (the `Toast` mapping, one vocabulary).
    fn icon_name(&self) -> IconName {
        match self.severity {
            Severity::Error => IconName::CircleAlert,
            Severity::Warning => IconName::TriangleAlert,
            Severity::Success => IconName::CircleCheck,
            Severity::Info => IconName::Info,
        }
    }
}

impl RenderOnce for ErrorPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Test hooks: `VisualTestContext::debug_bounds` finds the callout's texts and
        // the link under the keys the selector functions in this module hand out. The
        // text keys derive from the exact strings the labels render: label and
        // key move together, so wording drift turns a test red instead of green.
        let kind_selector = error_kind_selector(self.kind);
        let title_selector = error_title_selector(&self.title);
        let message_label = self.message.clone();
        let message_selector = error_message_selector(&message_label);
        let fix_label = suggested_fix_label(&self.suggested_fix);
        let fix_selector = fix_label_selector(&fix_label);
        // The Console is a later change: `console::Focus` is not registered yet, so the
        // link is hidden rather than stubbed (REQ-RESP-08).
        let console_focus = cx.build_action(CONSOLE_FOCUS_ACTION, None).is_ok();
        let icon_name = self.icon_name();

        v_flex()
            .size_full()
            .px(DynamicSpacing::Base06.rems(cx))
            .py(DynamicSpacing::Base04.rems(cx))
            .child(
                v_flex()
                    .w_full()
                    .gap(DynamicSpacing::Base03.rems(cx))
                    .px(DynamicSpacing::Base04.rems(cx))
                    .py(DynamicSpacing::Base03.rems(cx))
                    .rounded_md()
                    .border_1()
                    .bg(self.severity.background(cx))
                    .border_color(self.severity.border(cx))
                    .text_color(self.severity.color(cx))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(DynamicSpacing::Base03.rems(cx))
                            .child(Icon::new(icon_name).size(IconSize::Small))
                            .child(
                                div()
                                    .id(child_id(&self.id, "kind"))
                                    .min_w_0()
                                    .tooltip(Tooltip::text(self.title.clone()).builder())
                                    .debug_selector(move || kind_selector)
                                    .child(
                                        // The title is the rendered text its own debug
                                        // key derives from, and the outer div keeps the
                                        // kind key the older callers pin their tests to.
                                        div()
                                            .min_w_0()
                                            .debug_selector(move || title_selector)
                                            .child(
                                                Label::new(self.title.clone())
                                                    .size(LabelSize::Small)
                                                    .truncate(),
                                            ),
                                    ),
                            ),
                    )
                    // The message and the fix wrap, never truncate: both are the reason
                    // the send failed and must be readable in full without a tooltip.
                    .child(
                        div()
                            .min_w_0()
                            .debug_selector(move || message_selector)
                            .child(Label::new(message_label)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .debug_selector(move || fix_selector)
                            .child(Label::new(fix_label).size(LabelSize::Small)),
                    )
                    .when_some(self.set_secret, |callout, row| callout.child(row))
                    .map(|this| {
                        if console_focus {
                            this.child(
                                div()
                                    .debug_selector(|| OPEN_CONSOLE_SELECTOR.to_owned())
                                    .child(
                                        Button::new(
                                            child_id(&self.id, "open-console"),
                                            "Open in Console",
                                        )
                                        .size(ButtonSize::Compact)
                                        .start_icon(Icon::new(IconName::ExternalLink))
                                        .tooltip(Tooltip::text("Show this failure in the Console"))
                                        .on_click(
                                            |_event, window, cx| {
                                                // The link renders only while the action
                                                // exists (above); dispatching it is the whole
                                                // handler — there is no no-op path to click.
                                                if let Ok(action) =
                                                    cx.build_action(CONSOLE_FOCUS_ACTION, None)
                                                {
                                                    window.dispatch_action(action, cx);
                                                }
                                            },
                                        ),
                                    ),
                            )
                        } else {
                            this
                        }
                    }),
            )
    }
}

/// How serious this failure is: PRD §8.6 marks a cancelled send as info level, every
/// other kind as an error.
fn severity(error: &TransportError) -> Severity {
    match error {
        TransportError::Cancelled => Severity::Info,
        _ => Severity::Error,
    }
}

/// The error's kind key: its variant name. `http_engine` exposes no kind label of its
/// own; this key is the panel's stable identity in test selectors (never rendered —
/// [`error_title`] is what the user reads). The match is exhaustive on purpose, so a new
/// variant fails to compile here instead of rendering an anonymous error.
fn error_kind(error: &TransportError) -> &'static str {
    match error {
        TransportError::InvalidUrl { .. } => "InvalidUrl",
        TransportError::Dns { .. } => "Dns",
        TransportError::Connect { .. } => "Connect",
        TransportError::Tls { .. } => "Tls",
        TransportError::Timeout { .. } => "Timeout",
        TransportError::TooManyRedirects { .. } => "TooManyRedirects",
        TransportError::Proxy { .. } => "Proxy",
        TransportError::Protocol { .. } => "Protocol",
        TransportError::Io { .. } => "Io",
        TransportError::FileNotFound { .. } => "FileNotFound",
        TransportError::FileOutsideWorkspace { .. } => "FileOutsideWorkspace",
        TransportError::UnresolvedSecret { .. } => "UnresolvedSecret",
        TransportError::Cancelled => "Cancelled",
    }
}

/// The callout's title: how the failure is named for a person (PRD §8.6), not the enum
/// variant the code uses ("Invalid URL", "TLS error"). Exhaustive on purpose, like
/// [`error_kind`], so a new variant fails to compile instead of titling itself.
fn error_title(error: &TransportError) -> &'static str {
    match error {
        TransportError::InvalidUrl { .. } => "Invalid URL",
        TransportError::Dns { .. } => "DNS error",
        TransportError::Connect { .. } => "Connection failed",
        TransportError::Tls { .. } => "TLS error",
        TransportError::Timeout { .. } => "Timeout",
        TransportError::TooManyRedirects { .. } => "Too many redirects",
        TransportError::Proxy { .. } => "Proxy error",
        TransportError::Protocol { .. } => "Protocol error",
        TransportError::Io { .. } => "I/O error",
        TransportError::FileNotFound { .. } => "File not found",
        TransportError::FileOutsideWorkspace { .. } => "File outside the workspace",
        TransportError::UnresolvedSecret { .. } => "Unresolved secret",
        TransportError::Cancelled => "Cancelled",
    }
}

#[cfg(test)]
#[path = "error_panel_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "error_panel_titles_tests.rs"]
mod title_tests;

#[cfg(test)]
#[path = "error_panel_selector_tests.rs"]
mod selector_tests;
