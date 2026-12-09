//! Sending the request this tab edits, and cancelling it (PRD REQ-HTTP-12, REQ-RESP-01).
//!
//! `request::Send` (Ctrl/Cmd-Enter) sends through [`HttpClient::send_request`] and
//! stores the task in `RequestEditor::pending_send`: replacing it cancels the request
//! before it, exactly as AGENTS.md prescribes for a dropped `Task`. `request::Cancel`
//! (Escape) drops the task and aborts the connection.
//!
//! The send is the full pipeline: the draft resolves against the editor's own
//! scopes — `RequestEditor`'s `scopes`, the very stack the fields highlight and hover
//! against — the Auth tab's auth applies, referenced secrets come from the keychain
//! through the editor's `variable_hover` `SecretSources`, and the client records
//! history. One variable set feeds the highlighting, the pre-send check and the request
//! on the wire. Every finished send records exactly one Console outcome and every
//! failed send one Console Error entry (REQ-CON-01, REQ-CON-04); a cancelled send
//! records none here, because `console::watch` in the binary already records it
//! (REQ-HTTP-12) — never a second write. What the send produced lands in the
//! [`response_viewer::ResponseView`] embedded below the request panes — its own
//! status line and body — while the editor keeps the [`StatusLine`] facts computed from
//! the response so `RequestEditor::status_line()` still reports them. A failure lands
//! inline under the URL bar as the transport's own [`TransportError::user_message`] and
//! [`TransportError::suggested_fix`], verbatim, never re-worded here (AGENTS.md — errors
//! reach the user), and in the embedded viewer's error panel — one wording, shown both
//! where the send happened and where responses live. A TLS failure's inline display
//! additionally offers "Disable verification for this request" (REQ-HTTP-10): it pins
//! `verify_tls` off on this request's draft and sends again, with the warning badge
//! beside Send for as long as the override is on. No global setting is ever changed
//! from here.
//!
//! Every tab sends as its own [`SendOwner`] — its entity id — so a send replaces only
//! this tab's previous send and a cancel drops only this tab's: two tabs sending at once
//! each get their own response (REQ-HTTP-12). A send whose auth added no credential —
//! incomplete or unsupported (REQ-HTTP-06) — shows a hint under the URL row
//! (`auth_warning`), and its warning reaches the Console with the outcome.
//!
//! `Decision:` the editor sends through the [`RequestClient`] global instead of holding
//! a client of its own: `new_request`'s app-level handler constructs `RequestEditor` and
//! has no transport to build a client from, and this module keeps
//! `new_request.rs` untouched. The app installs the client (the app builds it on
//! `ReqwestTransport`); tests install one backed by `http_engine::test_support`'s
//! `FakeTransport`. `request_editor::init` cannot install one either: the transport is
//! an app-level wiring decision.

use std::sync::Arc;
use std::time::Duration;

use api_model::{Auth, HttpRequest};
use console::{ConsoleStore, record_error, record_outcome, record_warnings};
use gpui::{App, Context, Entity, Global, Role, Window};
use http_engine::{
    HttpClient, PipelineError, Response, ResponseBody, SendInput, SendOutcome, SendOwner,
    TransportError, Warning, presend_warnings,
};
use pustman_actions::request;
use response_viewer::ResponseView;
use ui::prelude::*;
use variables::DynamicValues;

use crate::RequestEditor;
use crate::settings_tab::SettingChange;
use crate::unresolved_warning::{UnresolvedWarning, unresolved_names};

/// Test hook: the button that sends the request, when nothing is in flight.
pub const SEND_BUTTON_SELECTOR: &str = "send-button";

/// Test hook: the same button while a request is in flight, when it reads "Cancel".
pub const CANCEL_BUTTON_SELECTOR: &str = "cancel-button";

/// Test hook: the status line — now the embedded [`response_viewer::ResponseView`]'s
/// own (the rendering lives outside the editor). Re-exported so `send`'s callers
/// and tests keep exactly one key for the one status line on screen.
pub use response_viewer::STATUS_LINE_SELECTOR;

/// Test hook: the inline failure under the URL bar.
pub const INLINE_ERROR_SELECTOR: &str = "inline-error";

/// Test hook: the warning badge beside Send while TLS verification is off for this
/// request.
pub const TLS_BADGE_SELECTOR: &str = "tls-verification-badge";

/// Test hook: the "Disable verification for this request" offer on a TLS failure.
pub const TLS_OFFER_SELECTOR: &str = "disable-tls-verification";

/// Test hook: the hint under the URL row when the last send went out without the
/// credentials its auth was configured for (REQ-HTTP-06).
pub const AUTH_WARNING_SELECTOR: &str = "auth-warning";

/// The HTTP client every request tab sends through. The app installs it once at
/// startup; a test installs one backed by `FakeTransport`.
pub struct RequestClient(pub Entity<HttpClient>);

impl Global for RequestClient {}

/// Cancel `owner`'s send at the app's client, when one is installed.
pub(crate) fn cancel_client_send(owner: SendOwner, cx: &mut App) {
    if let Some(client) = cx
        .try_global::<RequestClient>()
        .map(|client| client.0.clone())
    {
        client.update(cx, |client, cx| client.cancel_as(owner, cx));
    }
}

/// Install the client the request editor sends through.
pub fn set_http_client(client: Entity<HttpClient>, cx: &mut App) {
    cx.set_global(RequestClient(client));
}

/// Why a send failed and what to do about it, shown inline under the URL bar — where
/// the send happened. Both texts come from the transport, untouched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineError {
    /// [`TransportError::user_message`]: what happened.
    pub message: String,
    /// [`TransportError::suggested_fix`]: what to do about it.
    pub fix: String,
}

impl InlineError {
    /// The inline form of a session's error event: a short preview, since a refused
    /// upgrade can quote a whole HTML page. The full text stays on the session log's
    /// Error row and in the Console entry.
    pub fn session_preview(message: &str) -> Self {
        const PREVIEW_LINES: usize = 2;
        const PREVIEW_CHARS: usize = 200;
        let mut preview = message
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(PREVIEW_LINES)
            .collect::<Vec<_>>()
            .join(" ");
        let cut = preview.chars().count() > PREVIEW_CHARS
            || message
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count()
                > PREVIEW_LINES;
        if preview.chars().count() > PREVIEW_CHARS {
            preview = preview.chars().take(PREVIEW_CHARS).collect();
        }
        if cut {
            preview = format!("{}…", preview.trim_end());
        }
        Self {
            message: preview,
            fix: if cut {
                "The full message is on the Error row of the session log and in the Console."
                    .to_string()
            } else {
                String::new()
            },
        }
    }

    /// The inline form of a transport failure: both texts, verbatim.
    fn from_transport(error: &TransportError) -> Self {
        Self {
            message: error.user_message(),
            fix: error.suggested_fix().to_string(),
        }
    }

    /// Whether `view`'s error panel shows this very failure: a send that failed on an
    /// unresolved secret, whose panel carries the "Set <name>" buttons. The URL row
    /// then leaves it to the panel rather than saying it twice; the state stays, for
    /// what reads it.
    pub(crate) fn is_shown_by(&self, view: &ResponseView) -> bool {
        view.unresolved_secret_names().is_some_and(|names| {
            *self
                == Self::from_transport(&TransportError::UnresolvedSecret {
                    names: names.to_vec(),
                })
        })
    }
}

/// A held-back send's warning bar now offers what a previous send's unresolved-secret
/// failure offered ("Set <name>", and "Send anyway" besides): that failure's panel and
/// inline error go, so the bar is the one notice. Any other previous outcome stays.
pub(crate) fn supersede_secret_failure(
    response_view: &Entity<ResponseView>,
    inline_error: &mut Option<InlineError>,
    cx: &mut App,
) {
    if response_view.read(cx).unresolved_secret_names().is_none() {
        return;
    }
    response_view.update(cx, |view, cx| view.clear(cx));
    *inline_error = None;
}

/// The facts of the last response, as `RequestEditor::status_line()` reports them: the
/// code, the reason phrase, the total time and the body size (REQ-RESP-01). The
/// rendering lives in `response_viewer`'s own status line now; these facts stay
/// so the accessor keeps working. A fact the transport did not measure is [`None`] and
/// renders as "—", never estimated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusLine {
    pub status: u16,
    pub reason: String,
    pub total: Option<Duration>,
    pub size: Option<u64>,
}

impl StatusLine {
    fn from_response(response: &Response) -> Self {
        Self {
            status: response.status,
            reason: response.reason.clone(),
            total: response.timings.total,
            size: body_size(&response.body),
        }
    }
}

/// The bytes a body is known to carry. A streamed file's length is not observable here,
/// so it stays [`None`] rather than being guessed.
fn body_size(body: &ResponseBody) -> Option<u64> {
    match body {
        ResponseBody::Bytes(bytes) => Some(bytes.len() as u64),
        ResponseBody::File { .. } | ResponseBody::EventStream(_) => None,
        ResponseBody::Spilled { total_len, .. } => Some(*total_len),
    }
}

impl RequestEditor {
    /// Whether a send is still in flight — what the Send button renders "Cancel" from.
    pub fn is_sending(&self) -> bool {
        self.pending_send.is_some()
    }

    /// Why the last send failed, if it did.
    pub fn inline_error(&self) -> Option<&InlineError> {
        self.inline_error.as_ref()
    }

    /// The failure on display was earned by the request as it was: an edit makes it
    /// stale, so the edit clears it — and the TLS offer that belongs to that
    /// very failure with it. The response pane keeps the failure as the record of the
    /// last send; the next send shows whatever its own request earns.
    pub(super) fn clear_stale_error(&mut self) {
        self.inline_error = None;
        self.tls_offer_error = None;
    }

    /// The facts of the last response, if a send has completed.
    pub fn status_line(&self) -> Option<&StatusLine> {
        self.status_line.as_ref()
    }

    /// The label on the send button: "Cancel" while a request is in flight.
    pub fn send_button_label(&self) -> &'static str {
        if self.is_sending() { "Cancel" } else { "Send" }
    }

    /// `request::Send` (Ctrl/Cmd-Enter) — the keyboard's side of the Send button.
    pub(super) fn handle_send(
        &mut self,
        _: &request::Send,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The send closes the split Send's menu; the keyboard must not go with it.
        if self.send_menu.is_some() {
            window.focus(&self.focus_handle, cx);
        }
        self.start_send(cx);
    }

    /// `request::Cancel` (Escape) — cancel the send in flight. With nothing to cancel it
    /// keeps bubbling: the keystroke is not this editor's to consume.
    pub(super) fn handle_cancel(
        &mut self,
        _: &request::Cancel,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_sending() {
            cx.propagate();
            return;
        }
        self.cancel_send(cx);
    }

    /// Send the draft. The send task lands in `pending_send`, so a send while one is
    /// still in flight replaces — and so cancels — the request before it. A draft that
    /// would use unresolved variables is held back instead: the warning bar lists them
    /// and "Send anyway" is the only way past it (REQ-VAR-07).
    pub fn start_send(&mut self, cx: &mut Context<Self>) {
        self.begin_send(cx, false);
    }

    /// The warning bar's "Send anyway" (REQ-VAR-07): send with the unresolved names left
    /// literal — the bar's explicit choice, never a keystroke. The bar goes with the
    /// send, and the warning travels with the outcome into the Console.
    pub(super) fn send_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unresolved_warning = None;
        self.begin_send(cx, true);
        // The button this click landed on is gone with the bar; a keyboard user's focus
        // must not disappear with it.
        window.focus(&self.focus_handle, cx);
    }

    /// Send the draft; `send_unresolved` names the one caller that means "anyway".
    /// The pre-send check and the send resolve against the same `self.scopes`, so the
    /// bar only ever holds names really unresolved against the editor's scopes, and
    /// those names stay literal and go out as they are (REQ-VAR-07).
    fn begin_send(&mut self, cx: &mut Context<Self>, send_unresolved: bool) {
        // A send closes the split Send's menu, however it was started (`send_menu`).
        self.send_menu = None;
        let Some(client) = cx
            .try_global::<RequestClient>()
            .map(|client| client.0.clone())
        else {
            self.tls_offer_error = None;
            self.inline_error = Some(InlineError {
                message: String::from("Pustman's HTTP client is not available."),
                fix: String::from("Restart the app — the request was not sent."),
            });
            cx.notify();
            return;
        };
        // What the send carries is also what a failure's Console entry names. The
        // pre-send check's own names, keychain secrets included: the bar and the
        // recorded warnings see the same list.
        let sent = self.draft.clone();
        let ancestors = self.auth_ancestors(cx);
        let warnings = match self.presend_check(&ancestors) {
            Ok(warnings) => warnings,
            Err(error) => {
                self.fail_send(&sent, &error, &[], None, cx);
                return;
            }
        };
        if !send_unresolved && let Some(names) = unresolved_names(&warnings) {
            self.unresolved_warning = Some(UnresolvedWarning::new(names.to_vec()));
            supersede_secret_failure(&self.response_view, &mut self.inline_error, cx);
            cx.notify();
            return;
        }
        self.unresolved_warning = None;
        // A body file that can point outside the workspace is read only once the user
        // confirmed it (`outside_file_confirm`).
        let outside_files = crate::outside_file_confirm::unconfirmed_body_files(&sent.body, cx);
        if !outside_files.is_empty() {
            self.outside_files = outside_files;
            cx.notify();
            return;
        }
        self.outside_files.clear();
        // The response region starts over with the send: its old facts and panes must
        // never show beside what this send produces.
        self.clear_previous_response(cx);
        let input = SendInput {
            request: sent.clone(),
            // The Auth tab's parent chain, nearest first — `prepare`'s own contract —
            // so the wire carries exactly the effective auth the tab previews. It is
            // empty for now: nothing calls `AuthTab::set_parents` outside tests yet.
            ancestors,
            // The send runs on the background executor and takes the stack by value
            // (`SendInput`), while the editor keeps sharing its own (an `Arc`) with
            // every field, so the send works on a `Clone` of it.
            scopes: self.scopes.as_ref().clone(),
            secrets: self.secret_sources.store.clone(),
            secret_key: self.secret_sources.key_of.clone(),
        };
        // The failed-send panel's copy of the very same inputs: the client takes
        // `SendInput` by value and the panel keeps this `Arc`, so its re-check resolves
        // against what this send ran — `SendInput` itself is not `Clone`.
        let captured_send = Arc::new(SendInput {
            request: input.request.clone(),
            ancestors: input.ancestors.clone(),
            scopes: input.scopes.clone(),
            secrets: Arc::clone(&input.secrets),
            secret_key: Arc::clone(&input.secret_key),
        });
        // The send is this tab's own: it replaces only this tab's previous send, never
        // another tab's (REQ-HTTP-12).
        let owner = SendOwner::from(cx.entity_id());
        // The history row keeps the folder this tab is bound to, if any: only a tab
        // reopened in that same folder may resolve its variables.
        let installation_key = self.installation_key().map(str::to_owned);
        let send_task = client.update(cx, |client, cx| {
            client.send_request_recorded_in(owner, input, installation_key, cx)
        });
        self.inline_error = None;
        self.tls_offer_error = None;
        self.pending_send = Some(cx.spawn(async move |this, cx| {
            let result = send_task.await;
            let landed = this.update(cx, |editor, cx| {
                editor.finish_send(result, sent, warnings, captured_send, cx)
            });
            if landed.is_err() {
                // Handled: the tab closed while the request was in flight; there is no
                // status line left to write to.
            }
        }));
        cx.notify();
    }

    /// Cancel the send in flight: dropping `pending_send` discards its result and
    /// [`HttpClient::cancel`] drops the task that holds the connection (REQ-HTTP-12).
    /// A user cancel is not a failure — no error is shown — but it does show its own
    /// state where responses live: the previous response must not survive
    /// beside it.
    pub fn cancel_send(&mut self, cx: &mut Context<Self>) {
        self.pending_send = None;
        self.show_cancelled_state(cx);
        // Only this tab's send: every other tab's keeps running (REQ-HTTP-12).
        cancel_client_send(SendOwner::from(cx.entity_id()), cx);
        cx.notify();
    }

    /// The cancelled state in the response region (the response states' "Client
    /// canceled"): the pane says the client stopped waiting — info level, not a
    /// failure (`response_viewer`'s error panel maps [`TransportError::Cancelled`] to
    /// severity info) — with the previous response gone.
    fn show_cancelled_state(&mut self, cx: &mut Context<Self>) {
        self.clear_previous_response(cx);
        self.response_view
            .update(cx, |view, cx| view.set_error(TransportError::Cancelled, cx));
    }

    /// Start the response region over: the previous response's facts
    /// (`RequestEditor::status_line`) and the panes below it must never survive into
    /// what the next outcome shows — a failed or cancelled send may not sit beside the
    /// old 200. [`response_viewer::ResponseView::clear`] is the clear: it resets
    /// what the region shows while keeping the entity — and its in-flight save/copy
    /// tasks — alive, and the error state replaces the strip only when the view
    /// holds no response of its own.
    fn clear_previous_response(&mut self, cx: &mut Context<Self>) {
        self.status_line = None;
        // The auth hint belongs to the previous send's outcome too.
        self.auth_warning = None;
        self.response_view.update(cx, |view, cx| view.clear(cx));
    }

    /// A send that failed before or at the transport: one Console Error entry
    /// (REQ-CON-01/04) and the failure shown inline, exactly as a transport failure is
    /// shown. This is the one place a failed send lands and the one place its Console
    /// entry is written — [`console::feed`]'s [`record_error`] does the redacting — and
    /// the warnings the send carried are recorded with it (REQ-VAR-07): a "Send anyway"
    /// failure names its unresolved variables exactly as a finished send's outcome does.
    /// `sent` is the request as the send had it, for the entry's summary line, and
    /// `captured_send` is the send's own inputs for the failed-send panel.
    ///
    /// `Decision:` the write keeps the [`ConsoleStore`]-global guard of the warned-send
    /// write it replaces: a host that has not installed the console store (an editor
    /// test without `console::init`) records nothing rather than crashing the send path.
    fn fail_send(
        &mut self,
        sent: &HttpRequest,
        error: &PipelineError,
        warnings: &[Warning],
        captured_send: Option<Arc<SendInput>>,
        cx: &mut Context<Self>,
    ) {
        // A pre-send failure can land while an earlier send of this tab is still in
        // flight: it is cancelled at the client too, or it keeps its connection open.
        if self.pending_send.take().is_some() {
            cancel_client_send(SendOwner::from(cx.entity_id()), cx);
        }
        self.clear_previous_response(cx);
        if cx.try_global::<ConsoleStore>().is_some() {
            record_error(Some(sent), error, cx);
            record_warnings(Some(sent), warnings, cx);
        }
        match error {
            PipelineError::Transport(error) => self.show_transport_error(error, captured_send, cx),
            // `ResolveError` carries no `suggested_fix` of its own (its `Display` names
            // the variables involved and nothing else), so only the message is its text.
            PipelineError::Resolve(error) => {
                self.tls_offer_error = None;
                self.inline_error = Some(InlineError {
                    message: error.to_string(),
                    fix: String::from("Check the variables this request references."),
                });
                cx.notify();
            }
            PipelineError::OAuthTokenMissing { reason } => {
                self.tls_offer_error = None;
                self.inline_error = Some(InlineError {
                    message: reason.user_message(),
                    fix: reason.suggested_fix().to_string(),
                });
                cx.notify();
            }
        }
    }

    /// Show `error` inline where the send happened: both texts verbatim (AGENTS.md —
    /// errors reach the user). The same failure also lands in the embedded
    /// [`response_viewer::ResponseView`]'s error panel, so it is visible both
    /// where the send happened and where responses live — one wording, two places.
    /// A TLS failure keeps its offer form in `tls_offer_error`, so "Disable
    /// verification for this request" renders for it — and, because the shown error
    /// must be that very failure, never for another error that replaces `inline_error`
    /// outside a send. On an `UnresolvedSecret` the send's own inputs go to the panel
    /// with the error ([`response_viewer::ResponseView::set_send_error`]): it must check
    /// THIS send — never one another tab left behind, and none at all when the failure
    /// came before the send was built.
    fn show_transport_error(
        &mut self,
        error: &TransportError,
        captured_send: Option<Arc<SendInput>>,
        cx: &mut Context<Self>,
    ) {
        let inline = InlineError::from_transport(error);
        // A server refusing our client certificate is not fixed by trusting it less.
        let offers_insecure_retry =
            matches!(error, TransportError::Tls { .. }) && !error.is_client_certificate_rejection();
        self.tls_offer_error = offers_insecure_retry.then(|| inline.clone());
        self.inline_error = Some(inline);
        let failed_send =
            captured_send.filter(|_| matches!(error, TransportError::UnresolvedSecret { .. }));
        self.response_view.update(cx, |view, cx| {
            view.set_send_error(error.clone(), failed_send, cx)
        });
        cx.notify();
    }

    /// The send ended: the response goes to the embedded
    /// [`response_viewer::ResponseView`] (and its facts to `status_line()`), or the
    /// failure shows inline and in the viewer's error panel through [`Self::fail_send`].
    /// Either way this is the send's one Console write (REQ-CON-01): a finished send's
    /// [`record_outcome`] carries its warnings into the Console with it (REQ-VAR-07),
    /// and a failed send's entry comes from [`Self::fail_send`], which records the
    /// warnings `begin_send` resolved the request with alongside the error. Those
    /// warnings are the pre-send check's own (REQ-VAR-07): empty unless the user sent
    /// past the warning bar.
    fn finish_send(
        &mut self,
        result: Result<SendOutcome, PipelineError>,
        sent: HttpRequest,
        warnings: Vec<Warning>,
        captured_send: Arc<SendInput>,
        cx: &mut Context<Self>,
    ) {
        self.pending_send = None;
        match result {
            Ok(outcome) => {
                self.status_line = Some(StatusLine::from_response(&outcome.response));
                self.inline_error = None;
                self.tls_offer_error = None;
                self.auth_warning = outcome
                    .warnings
                    .iter()
                    .find(|warning| {
                        matches!(
                            warning,
                            Warning::AuthIncomplete { .. } | Warning::AuthUnsupported { .. }
                        )
                    })
                    .map(Warning::user_message);
                if cx.try_global::<ConsoleStore>().is_some() {
                    record_outcome(&outcome, cx);
                }
                self.response_view
                    .update(cx, |view, cx| view.set_response(outcome.response, cx));
            }
            // A cancelled or replaced send is not a failure to report (REQ-HTTP-12) and
            // records nothing here: `console::watch` in the binary already records it.
            // It still shows its own state, so the previous response never sits beside
            // it.
            Err(PipelineError::Transport(TransportError::Cancelled)) => {
                self.show_cancelled_state(cx)
            }
            Err(error) => self.fail_send(&sent, &error, &warnings, Some(captured_send), cx),
        }
        cx.notify();
    }

    /// The end of the URL row: a "Sending…" note, the TLS badge and the Send/Cancel
    /// button. The response's own status line is the embedded
    /// [`response_viewer::ResponseView`]'s.
    pub(super) fn render_send_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_none()
            .gap(DynamicSpacing::Base03.rems(cx))
            .items_center()
            .children(self.render_sending(cx))
            .children(self.render_tls_badge(cx))
            // The split Send: the button and its chevron menu, joined (`send_menu`).
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .child(self.render_send_button(cx))
                    .children(self.render_send_menu(cx)),
            )
            .into_any_element()
    }

    /// The inline failure under the URL row, where the send happened.
    pub(super) fn render_send_error(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.inline_error
            .clone()
            .filter(|error| !error.is_shown_by(self.response_view.read(cx)))
            .map(|error| self.render_inline_error(&error, cx))
    }

    /// Why the last send went out without credentials, if it did (REQ-HTTP-06): an
    /// incomplete or unsupported auth, in [`Warning::user_message`]'s wording — the
    /// Console's entry for the same send says the same thing.
    pub fn auth_warning(&self) -> Option<&str> {
        self.auth_warning.as_deref()
    }

    /// The auth hint under the URL row while the last send went out without the
    /// credentials its auth was configured for: the user learns it here, not from a 401.
    pub(super) fn render_auth_warning(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let message = SharedString::from(self.auth_warning.clone()?);
        Some(
            h_flex()
                .id(ElementId::Name(SharedString::new_static(
                    AUTH_WARNING_SELECTOR,
                )))
                .debug_selector(|| AUTH_WARNING_SELECTOR.to_string())
                .role(Role::Status)
                .aria_label(message.clone())
                .min_w_0()
                .gap(DynamicSpacing::Base02.rems(cx))
                .items_center()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(IconSize::Small)
                        .color(Color::Warning),
                )
                .child(
                    Label::new(message)
                        .size(LabelSize::Small)
                        .color(Color::Warning),
                )
                .into_any_element(),
        )
    }

    /// The Auth tab's parent chain, nearest first — `prepare`'s own contract — so the
    /// pre-send check and the wire see exactly the effective auth the tab previews.
    pub(super) fn auth_ancestors(&self, cx: &App) -> Vec<Auth> {
        self.auth_tab
            .read(cx)
            .parents()
            .iter()
            .map(|(_, auth)| auth.clone())
            .collect()
    }

    /// The pre-send check (REQ-VAR-07): [`presend_warnings`] — the request's and its
    /// effective auth's unresolved names, exactly what the send resolves — against the
    /// editor's own scopes, minus the names the keychain resolves at send
    /// ([`Self::drop_keychain_resolved`]).
    pub(super) fn presend_check(&self, ancestors: &[Auth]) -> Result<Vec<Warning>, PipelineError> {
        let ancestors: Vec<&Auth> = ancestors.iter().collect();
        presend_warnings(
            &self.draft,
            &ancestors,
            &self.scopes,
            &mut DynamicValues::new(),
        )
        .map(|warnings| self.drop_keychain_resolved(warnings))
    }

    /// "Sending…" beside the button while a request is in flight — the one piece of
    /// send state this row still shows (the response's facts are the viewer's status
    /// line now).
    fn render_sending(&self, _cx: &App) -> Option<AnyElement> {
        self.is_sending().then(|| {
            Label::new(SharedString::new_static("Sending…"))
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
        })
    }

    /// The failure under the URL bar: what happened, what to do about it, and — for
    /// the TLS failure the offer belongs to — the way past it (REQ-HTTP-10).
    fn render_inline_error(&self, error: &InlineError, cx: &Context<Self>) -> AnyElement {
        let offers_tls_disable = self.tls_offer_error.as_ref() == Some(error);
        v_flex()
            .debug_selector(|| INLINE_ERROR_SELECTOR.to_string())
            .gap(DynamicSpacing::Base01.rems(cx))
            .child(
                Label::new(SharedString::from(error.message.clone()))
                    .size(LabelSize::Small)
                    .color(Color::Error),
            )
            .child(
                Label::new(SharedString::from(error.fix.clone()))
                    .size(LabelSize::Small)
                    .color(Color::Hint),
            )
            .children(offers_tls_disable.then(|| self.render_tls_offer(cx)))
            .into_any_element()
    }

    /// The way past a self-signed or otherwise untrusted certificate: pin verification
    /// off on THIS request and send it again. A [`Button`], so it is a tab stop Enter
    /// and Space activate — a secondary warning button sized to its label (
    /// a stretched `Outlined` box read like a text input).
    fn render_tls_offer(&self, cx: &Context<Self>) -> AnyElement {
        h_flex()
            .debug_selector(|| TLS_OFFER_SELECTOR.to_string())
            .self_start()
            .child(
                Button::new(
                    "disable-tls-verification",
                    SharedString::new_static("Disable verification for this request"),
                )
                .size(ButtonSize::Medium)
                .style(ButtonStyle::Tinted(TintColor::Warning))
                .tooltip(Tooltip::text(SharedString::new_static(
                    "Turn TLS verification off for this request only, then send it again",
                )))
                .on_click(cx.listener(|this, _event, window, cx| {
                    this.disable_verification_and_resend(window, cx)
                })),
            )
            .into_any_element()
    }

    /// The offer on a TLS failure (REQ-HTTP-10, the HTTP acceptance criterion about
    /// self-signed servers): pin `verify_tls` off on this draft — the Settings tab
    /// reflects it and the badge shows — then call the existing send path again. The
    /// draft is written first so the send below carries it: the tab's change event
    /// would only reach the draft after this update, too late here. A global setting
    /// is never changed.
    ///
    /// Focus goes back to the editor, because the offer's own error is about to be
    /// replaced by the re-send's outcome: the button this click landed on disappears
    /// with it, and a keyboard user's focus must not disappear too.
    pub(super) fn disable_verification_and_resend(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_setting_change(SettingChange::VerifyTls(Some(false)), cx);
        self.settings_tab
            .update(cx, |tab, cx| tab.reseed(&self.draft, cx));
        window.focus(&self.focus_handle, cx);
        self.start_send(cx);
    }

    /// The persistent warning beside Send while TLS verification is off for this
    /// request (REQ-HTTP-10) — a badge, not a toast: it stays up until the request
    /// verifies again, and the text says what the color repeats.
    fn render_tls_badge(&self, _cx: &App) -> Option<AnyElement> {
        let verification_off = self
            .draft
            .settings
            .as_ref()
            .and_then(|settings| settings.verify_tls)
            == Some(false);
        if !verification_off {
            return None;
        }
        Some(
            h_flex()
                .id(ElementId::Name(SharedString::new_static(
                    "tls-verification-badge",
                )))
                .debug_selector(|| TLS_BADGE_SELECTOR.to_string())
                .role(Role::Status)
                .aria_label(SharedString::new_static(
                    "Warning: TLS certificate verification is disabled for this request",
                ))
                .tooltip(
                    Tooltip::text(SharedString::new_static(
                        "TLS certificate verification is off for this request only — the \
                         global default is unchanged",
                    ))
                    .builder(),
                )
                .child(
                    Badge::new(SharedString::new_static("TLS verification off"))
                        .severity(Severity::Warning)
                        .icon(IconName::TriangleAlert),
                )
                .into_any_element(),
        )
    }

    /// The Send button — "Cancel" while a request is in flight, with the keystroke that
    /// does the same thing spelled out in its tooltip.
    fn render_send_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let in_flight = self.is_sending();
        let label = self.send_button_label();
        let button = Button::new("send-request", SharedString::new_static(label))
            .style(if in_flight {
                ButtonStyle::Outlined
            } else {
                ButtonStyle::Filled
            })
            .size(ButtonSize::Large)
            .when(!in_flight, |button| {
                button.start_icon(Icon::new(IconName::Send))
            })
            // The keystroke lives in the tooltip, not on the button: a key chip on the
            // filled accent background is unreadable.
            .tooltip(if in_flight {
                Tooltip::for_action("Cancel the request in flight", &request::Cancel)
            } else {
                Tooltip::for_action("Send", &request::Send)
            })
            .on_click(cx.listener(|this, _event, _window, cx| {
                if this.is_sending() {
                    this.cancel_send(cx);
                } else {
                    this.start_send(cx);
                }
            }));
        // The selector is the state the button renders in, so a test sees which of the
        // two rendered.
        div()
            .debug_selector(move || {
                if in_flight {
                    CANCEL_BUTTON_SELECTOR
                } else {
                    SEND_BUTTON_SELECTOR
                }
                .to_string()
            })
            .child(button)
            .into_any_element()
    }
}

/// The editor's release hook: cancel the closed tab's own send, and nothing else — the
/// client keeps one pending send per tab ([`SendOwner`]), so the other tabs' sends run on.
/// The cancel goes through the client, so the send gets its cancelled history row and the
/// Console its one cancelled entry (`console::watch`).
pub(crate) fn cancel_send_on_release(owner: SendOwner, editor: &mut RequestEditor, cx: &mut App) {
    if editor.pending_send.take().is_none() {
        return;
    }
    if let Some(client) = cx
        .try_global::<RequestClient>()
        .map(|client| client.0.clone())
    {
        client.update(cx, |client, cx| client.cancel_as(owner, cx));
    }
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "send_pipeline_tests.rs"]
mod pipeline_tests;

#[cfg(test)]
#[path = "send_row_height_tests.rs"]
mod row_height_tests;

#[cfg(test)]
#[path = "send_warned_failure_tests.rs"]
mod warned_failure_tests;

#[cfg(test)]
#[path = "send_offer_tests.rs"]
mod offer_tests;

#[cfg(test)]
#[path = "send_tabs_tests.rs"]
mod tabs_tests;

#[cfg(test)]
#[path = "send_presend_failure_cancel_tests.rs"]
mod presend_failure_cancel_tests;

#[cfg(test)]
#[path = "send_tab_close_tests.rs"]
mod tab_close_tests;

#[cfg(test)]
#[path = "send_auth_warning_tests.rs"]
mod auth_warning_tests;

#[cfg(test)]
#[path = "send_clear_save_tests.rs"]
mod clear_save_tests;
