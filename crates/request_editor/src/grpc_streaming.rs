//! Streaming gRPC calls in the editor (REQ-GRPC-06): server-streaming,
//! client-streaming and bidirectional methods run as one session shown in the Message
//! log (`response_viewer`'s [`SessionLog`], as WebSocket and SSE show theirs).
//!
//! - Invoke on a streaming method starts `grpc_client::streaming::start_stream` on the
//!   tokio runtime; the session [`Task`] lives in the editor, so closing the tab drops
//!   it and the call with it.
//! - A server-streaming method sends the Message tab's message and half-closes at once.
//!   Client and bidirectional streams send the Message tab's message on each Send, until
//!   "End stream" half-closes the request side; replies keep arriving until the status.
//! - The target, metadata, auth and message resolve their `{{variables}}` as unary
//!   Invoke's do (`resolve_grpc`, secrets first): an unset secret stops the call before
//!   anything is dialed. The History row carries the service, method and installation key.
//! - Cancel aborts the call; the status line then reads `CANCELLED (1)`.
//! - Every event is redacted with the resolved call's secrets (`resolve_grpc`) before it reaches
//!   the log, and recorded into the same Console entry / History row recorder unary
//!   calls use ([`SessionRecording`]).
//! - The controls are actions, so the command palette lists them: `grpc: send stream
//!   message`, `grpc: end stream`, `grpc: cancel stream`.

use std::sync::Arc;

use api_model::{CloseReason, SecretValues, SessionEvent, redact_text};
use futures::{FutureExt as _, StreamExt as _};
use gpui::{
    AnyElement, AsyncApp, Context, Entity, Role, SharedString, Subscription, Task, WeakEntity,
    Window,
};
use gpui_tokio::Tokio;
use grpc_client::descriptors::{MethodInfo, MethodKind};
use grpc_client::streaming::{GrpcStreamError, GrpcStreamHandle, start_stream};
use grpc_client::unary::{GrpcError, GrpcStatus};
use prost_reflect::DescriptorPool;
use response_viewer::session_log::SessionLog;
use response_viewer::session_store::{PreparedEvent, SessionStore};
use ui::prelude::*;

use super::{
    GrpcEditor, MESSAGE_TAB_INDEX, PROTOCOL, grpc_history_shape, resolve_grpc, suggested_fix,
};
use crate::send::InlineError;
use crate::session_recording::SessionRecording;

gpui::actions!(
    grpc,
    [
        /// Sends the Message tab's message on the open client or bidirectional stream.
        SendStreamMessage,
        /// Ends the request stream (half-close); replies keep arriving until the status.
        EndStream,
        /// Cancels the running gRPC stream.
        CancelStream,
    ]
);

/// The most stream events handled together; a larger burst is split so the log keeps
/// redrawing while it drains.
const STREAM_BATCH_MAX: usize = 256;

/// The debug selector of the stream's status line above the Message log.
pub const GRPC_STREAM_STATUS_SELECTOR: &str = "grpc-stream-status";

/// The debug selector of the Send / "End stream" controls on the Message tab.
pub const GRPC_STREAM_CONTROLS_SELECTOR: &str = "grpc-stream-controls";

/// Where the current streaming call is.
#[derive(Clone, Debug, PartialEq)]
pub enum StreamPhase {
    /// No streaming call was made in this tab.
    Idle,
    /// The call is connecting; nothing can be sent yet.
    Starting,
    /// The call runs; `half_closed` once the request side ended.
    Open { half_closed: bool },
    /// The call reached a status.
    Ended(GrpcStatus),
    /// The call never reached a status (it could not connect).
    Failed,
}

/// The streaming session of a gRPC tab: its log and the call in flight.
pub(super) struct GrpcStream {
    store: Entity<SessionStore>,
    log: Entity<SessionLog>,
    phase: StreamPhase,
    kind: MethodKind,
    /// The `service/method` the call was made for: an Ended status names it once the
    /// tab's method changed, so the status isn't read as the new method's.
    method: Option<(String, String)>,
    handle: Option<Arc<GrpcStreamHandle>>,
    /// The session; dropping it cancels the call.
    task: Option<Task<()>>,
    /// The call's Console entry and History row while it runs.
    recording: Option<SessionRecording>,
    /// What the call's events are redacted with.
    secrets: SecretValues,
    /// Finishes a live call's recording when the tab closes.
    _release: Subscription,
}

impl GrpcStream {
    pub(super) fn new(window: &mut Window, cx: &mut Context<GrpcEditor>) -> Self {
        let store = cx.new(|_| SessionStore::new(SecretValues::new()));
        let log = cx.new(|cx| SessionLog::new_in(store.clone(), window, cx));
        Self {
            store,
            log,
            phase: StreamPhase::Idle,
            kind: MethodKind::Unary,
            method: None,
            handle: None,
            task: None,
            recording: None,
            secrets: SecretValues::new(),
            _release: cx.on_release(|editor, cx| {
                if let Some(mut recording) = editor.stream.recording.take() {
                    recording.record(&SessionEvent::Closed {
                        reason: CloseReason::Client,
                    });
                    recording.finish(cx);
                }
            }),
        }
    }

    pub(super) fn is_live(&self) -> bool {
        matches!(self.phase, StreamPhase::Starting | StreamPhase::Open { .. })
    }

    /// Whether Send and "End stream" apply: an open client or bidirectional stream whose
    /// request side is still open.
    fn accepts_messages(&self) -> bool {
        matches!(self.kind, MethodKind::ClientStreaming | MethodKind::Bidi)
            && self.phase == (StreamPhase::Open { half_closed: false })
    }
}

/// `CODE (n)` and the message, as the status line reads it.
pub fn status_text(status: &GrpcStatus) -> String {
    if status.message.is_empty() {
        format!("{} ({})", status.code_name, status.code)
    } else {
        format!(
            "{} ({}) · {}",
            status.code_name, status.code, status.message
        )
    }
}

impl GrpcEditor {
    pub fn stream_phase(&self) -> &StreamPhase {
        &self.stream.phase
    }

    /// The Message log of the last streaming call.
    pub fn stream_log(&self) -> &Entity<SessionLog> {
        &self.stream.log
    }

    pub fn stream_store(&self) -> &Entity<SessionStore> {
        &self.stream.store
    }

    pub(super) fn is_streaming(&self) -> bool {
        self.stream.is_live()
    }

    /// Whether the chosen method streams: the response pane then shows the Message log.
    pub(super) fn shows_stream(&self) -> bool {
        self.chosen_method()
            .is_some_and(|method| method.kind != MethodKind::Unary)
    }

    /// Start the streaming call for `method`; the log restarts with it.
    pub(super) fn start_streaming(
        &mut self,
        method: MethodInfo,
        pool: DescriptorPool,
        cx: &mut Context<Self>,
    ) {
        let draft = self.draft.clone();
        let scopes = self.scopes.clone();
        let sources = self.secret_sources.clone();
        let installation_key = self.binding.installation_key().map(str::to_owned);
        let cleared = self.stream.store.update(cx, |store, cx| {
            let cleared = store.clear();
            cx.notify();
            cleared
        });
        // Dropping the old events deletes their spill files: file IO.
        cx.background_spawn(async move { drop(cleared) }).detach();
        self.stream.kind = method.kind;
        self.stream.method = Some((method.service.clone(), method.method.clone()));
        self.stream.phase = StreamPhase::Starting;
        self.stream.handle = None;
        self.stream.recording = None;
        self.stream.secrets = SecretValues::new();
        let network = settings::network_settings(cx);
        let secret_store = self.secret_sources.store.clone();
        self.stream.task = Some(cx.spawn(async move |this, cx| {
            // `prepare` reads the keychain: off the foreground. An unset secret stops
            // the call here, before anything is dialed.
            let resolved = cx
                .background_spawn({
                    let draft = draft.clone();
                    async move { resolve_grpc(&draft, &scopes, &sources) }
                })
                .await;
            let resolved = match resolved {
                Ok(resolved) => resolved,
                Err(error) => {
                    update(&this, cx, move |editor, cx| {
                        editor.stream.phase = StreamPhase::Idle;
                        editor.stream.task = None;
                        editor.inline_error = Some(error);
                        cx.notify();
                    });
                    return;
                }
            };
            let secrets = resolved.secrets;
            let request = resolved.request;
            let mut started = None;
            update(&this, cx, |editor, cx| {
                editor.stream.recording = Some(
                    SessionRecording::new(
                        PROTOCOL,
                        &request.target,
                        grpc_history_shape(&draft),
                        secrets.clone(),
                    )
                    .recorded_in(installation_key),
                );
                editor.stream.secrets = secrets.clone();
                started = Some(Tokio::spawn(cx, async move {
                    start_stream(&request, &pool, &network, Some(secret_store))
                }));
            });
            let Some(started) = started else {
                return;
            };
            let (handle, mut events) = match started.await {
                Ok(Ok(session)) => session,
                Ok(Err(error)) => {
                    update(&this, cx, move |editor, cx| {
                        editor.stream_failed_to_start(error, cx);
                    });
                    return;
                }
                // The runtime shut down: the app is quitting.
                Err(_) => return,
            };
            let handle = Arc::new(handle);
            let mut closed = false;
            update(&this, cx, |editor, cx| {
                editor.stream.handle = Some(handle);
                // Sending may start before the server answers: a client stream's
                // server sends its headers only with the reply. A server stream
                // half-closed when it started.
                editor.stream.phase = StreamPhase::Open {
                    half_closed: editor.stream.kind == MethodKind::ServerStreaming,
                };
                cx.notify();
            });
            while let Some(first) = events.next().await {
                // A fast server stream delivers many events at once: take every one that
                // is already waiting, so they cost one recording update, one spawn and
                // one log update together rather than each.
                let mut batch = vec![first];
                while batch.len() < STREAM_BATCH_MAX
                    && !matches!(batch.last(), Some(SessionEvent::Closed { .. }))
                {
                    match events.next().now_or_never() {
                        Some(Some(event)) => batch.push(event),
                        _ => break,
                    }
                }
                update(&this, cx, |editor, cx| {
                    editor.record_stream_events(&batch, cx)
                });
                closed = matches!(batch.last(), Some(SessionEvent::Closed { .. }));
                let error = batch.iter().rev().find_map(|event| match event {
                    SessionEvent::Error(error) => Some(error.message.clone()),
                    _ => None,
                });
                let prepared = Tokio::spawn(cx, {
                    let secrets = secrets.clone();
                    async move {
                        let mut prepared = Vec::with_capacity(batch.len());
                        for event in batch {
                            prepared.push(SessionStore::prepare(event, &secrets).await);
                        }
                        prepared
                    }
                });
                let prepared = match prepared.await {
                    Ok(prepared) => prepared,
                    Err(_) => return,
                };
                let end = closed.then(|| events.end());
                update(&this, cx, move |editor, cx| {
                    editor.on_stream_events(prepared, error, cx);
                    if let Some(end) = end {
                        editor.stream_ended(end.map(|end| end.status), cx);
                    }
                });
                if closed {
                    break;
                }
            }
            if !closed {
                // The events ran out without a status: the call failed.
                update(&this, cx, |editor, cx| editor.stream_ended(None, cx));
            }
        }));
        cx.notify();
    }

    fn on_stream_events(
        &mut self,
        prepared: Vec<std::io::Result<PreparedEvent>>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut failed = None;
        self.stream.store.update(cx, |store, cx| {
            for prepared in prepared {
                match prepared {
                    Ok(prepared) => store.push_prepared(prepared),
                    Err(error) => failed = Some(error),
                }
            }
            cx.notify();
        });
        if let Some(error) = failed {
            self.inline_error = Some(InlineError {
                message: format!("A message could not be kept in the log: {error}"),
                fix: String::new(),
            });
        }
        if let Some(message) = error {
            self.inline_error = Some(InlineError {
                message,
                fix: String::from(
                    "Check the target, the TLS switch on the Settings tab and that the server is running.",
                ),
            });
        }
        cx.notify();
    }

    fn record_stream_events(&mut self, events: &[SessionEvent], cx: &mut Context<Self>) {
        if let Some(recording) = self.stream.recording.as_mut() {
            for event in events {
                recording.record(event);
            }
            recording.publish(cx);
        }
    }

    /// End the session's Console entry and History row.
    fn finish_stream_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(recording) = self.stream.recording.take() {
            recording.finish(cx);
        }
    }

    fn stream_ended(&mut self, status: Option<GrpcStatus>, cx: &mut Context<Self>) {
        self.finish_stream_recording(cx);
        self.stream.phase = match status {
            Some(status) => StreamPhase::Ended(status),
            None => StreamPhase::Failed,
        };
        self.stream.handle = None;
        self.stream.task = None;
        cx.notify();
    }

    fn stream_failed_to_start(&mut self, error: GrpcError, cx: &mut Context<Self>) {
        self.stream.phase = StreamPhase::Failed;
        self.stream.task = None;
        // A transport error can quote the metadata it was sent with.
        let message = redact_text(&error.to_string(), &self.stream.secrets);
        let failed = SessionEvent::Error(api_model::SessionError {
            message: message.clone(),
        });
        self.record_stream_events(std::slice::from_ref(&failed), cx);
        self.finish_stream_recording(cx);
        self.push_to_log(failed, cx);
        self.inline_error = Some(InlineError {
            message,
            fix: suggested_fix(&error),
        });
        if let GrpcError::Message(error) = error {
            self.message_error = Some(error);
            self.focus_message_tab(cx);
        }
        cx.notify();
    }

    fn focus_message_tab(&mut self, cx: &mut Context<Self>) {
        self.active_tab = MESSAGE_TAB_INDEX;
        self.tab_bar
            .update(cx, |bar, cx| bar.set_selected(MESSAGE_TAB_INDEX, cx));
    }

    /// Send the Message tab's message on the open client or bidirectional stream.
    pub fn send_stream_message(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.stream.handle.clone() else {
            return;
        };
        if !self.stream.accepts_messages() {
            return;
        }
        if !self.draft.message.contains("{{") {
            let message = self.draft.message.clone();
            self.send_on_stream(&handle, &message, cx);
            return;
        }
        // A templated message resolves like the call did: off the foreground.
        let draft = self.draft.clone();
        let scopes = self.scopes.clone();
        let sources = self.secret_sources.clone();
        cx.spawn(async move |this, cx| {
            let resolved = cx
                .background_spawn(async move { resolve_grpc(&draft, &scopes, &sources) })
                .await;
            update(&this, cx, move |editor, cx| match resolved {
                Ok(resolved) => editor.send_on_stream(&handle, &resolved.request.message, cx),
                Err(error) => {
                    editor.inline_error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn send_on_stream(&mut self, handle: &GrpcStreamHandle, message: &str, cx: &mut Context<Self>) {
        match handle.send(message) {
            Ok(()) => {
                self.message_error = None;
                self.inline_error = None;
            }
            Err(GrpcStreamError::Message(error)) => {
                self.message_error = Some(error);
                self.focus_message_tab(cx);
            }
            Err(error @ GrpcStreamError::Closed) => {
                self.inline_error = Some(InlineError {
                    message: error.to_string(),
                    fix: String::from("Invoke again to start a new call."),
                });
            }
        }
        cx.notify();
    }

    /// End the request stream; the call ends when the server sends its status.
    pub fn end_stream(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = &self.stream.handle else {
            return;
        };
        if let StreamPhase::Open { half_closed } = &mut self.stream.phase {
            handle.half_close();
            *half_closed = true;
            cx.notify();
        }
    }

    /// Cancel the streaming call; the status line then reads `CANCELLED (1)`.
    ///
    /// The session task is dropped, which drops the call's events stream and so aborts
    /// the call (the server sees the stream reset). `GrpcStreamHandle::cancel` is not
    /// used: it half-closes before it cancels, so a bidirectional call can race to `OK`.
    pub fn cancel_stream(&mut self, cx: &mut Context<Self>) {
        if !self.stream.is_live() {
            return;
        }
        self.stream.task = None;
        self.stream.handle = None;
        let closed = SessionEvent::Closed {
            reason: CloseReason::Client,
        };
        self.record_stream_events(std::slice::from_ref(&closed), cx);
        self.finish_stream_recording(cx);
        self.stream.phase = StreamPhase::Ended(GrpcStatus {
            code_name: "CANCELLED",
            code: 1,
            message: String::from("Cancelled by the client"),
            details_json: None,
        });
        self.push_to_log(closed, cx);
        cx.notify();
    }

    /// Cancel a live call because the method, service or target it was made for
    /// changed; the status line goes back to idle.
    pub(super) fn abandon_stream(&mut self, cx: &mut Context<Self>) {
        if !self.stream.is_live() {
            return;
        }
        self.cancel_stream(cx);
        self.stream.phase = StreamPhase::Idle;
        cx.notify();
    }

    /// Add an event the editor made itself (not the server) to the Message log.
    fn push_to_log(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        let prepared = Tokio::spawn(cx, {
            let secrets = self.stream.secrets.clone();
            async move { SessionStore::prepare(event, &secrets).await }
        });
        cx.spawn(async move |this, cx| {
            if let Ok(prepared) = prepared.await {
                update(&this, cx, move |editor, cx| {
                    editor.on_stream_events(vec![prepared], None, cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn handle_send_stream_message(
        &mut self,
        _: &SendStreamMessage,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_stream_message(cx);
    }

    pub(super) fn handle_end_stream(
        &mut self,
        _: &EndStream,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_stream(cx);
    }

    pub(super) fn handle_cancel_stream(
        &mut self,
        _: &CancelStream,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_stream(cx);
    }

    /// Whether ctrl-enter (`request::Send`) should send on the stream rather than invoke.
    pub(super) fn stream_accepts_messages(&self) -> bool {
        self.stream.accepts_messages()
    }

    /// Send and "End stream" for a client or bidirectional method's Message tab; they
    /// stay in place, disabled, while they do not apply, so focus is not lost.
    pub(super) fn render_stream_controls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = self.chosen_method()?.kind;
        if !matches!(kind, MethodKind::ClientStreaming | MethodKind::Bidi) {
            return None;
        }
        let disabled = !self.stream.accepts_messages();
        Some(
            h_flex()
                .debug_selector(|| GRPC_STREAM_CONTROLS_SELECTOR.to_string())
                .gap(DynamicSpacing::Base04.rems(cx))
                .child(
                    Button::new("grpc-stream-send", SharedString::new_static("Send"))
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Filled)
                        .disabled(disabled)
                        .start_icon(Icon::new(IconName::Send))
                        .tooltip(Tooltip::for_action(
                            "Send this message on the stream",
                            &SendStreamMessage,
                        ))
                        .on_click(
                            cx.listener(|this, _event, _window, cx| this.send_stream_message(cx)),
                        ),
                )
                .child(
                    Button::new("grpc-stream-end", SharedString::new_static("End stream"))
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Outlined)
                        .disabled(disabled)
                        .tooltip(Tooltip::for_action(
                            "End the request stream; replies keep arriving",
                            &EndStream,
                        ))
                        .on_click(cx.listener(|this, _event, _window, cx| this.end_stream(cx))),
                )
                .into_any_element(),
        )
    }

    /// The method of the last streaming call when the tab has since moved to another
    /// method, as `service/method`.
    pub fn stream_method_if_changed(&self) -> Option<String> {
        let (service, method) = self.stream.method.as_ref()?;
        (*service != self.draft.service || *method != self.draft.method)
            .then(|| format!("{service}/{method}"))
    }

    /// The stream status line's text.
    pub fn stream_status_text(&self) -> String {
        match &self.stream.phase {
            StreamPhase::Idle => String::from("Invoke to start the stream."),
            StreamPhase::Starting => String::from("Connecting…"),
            StreamPhase::Open { half_closed: false } => String::from("Streaming"),
            StreamPhase::Open { half_closed: true } => {
                String::from("Request stream ended · waiting for the server")
            }
            StreamPhase::Ended(status) => match self.stream_method_if_changed() {
                Some(method) => format!("{method} · Status: {}", status_text(status)),
                None => format!("Status: {}", status_text(status)),
            },
            StreamPhase::Failed => String::from("The call ended without a status"),
        }
    }

    /// The response pane of a streaming method: the status line over the Message log.
    pub(super) fn render_stream_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let (color, icon) = match &self.stream.phase {
            StreamPhase::Idle => (Color::Muted, IconName::Play),
            StreamPhase::Starting => (Color::Muted, IconName::LoaderCircle),
            StreamPhase::Open { .. } => (Color::Success, IconName::Circle),
            StreamPhase::Ended(status) => (
                if status.code == 0 {
                    Color::Success
                } else {
                    Color::Error
                },
                if status.code == 0 {
                    IconName::Check
                } else {
                    IconName::TriangleAlert
                },
            ),
            StreamPhase::Failed => (Color::Error, IconName::TriangleAlert),
        };
        let text = SharedString::from(self.stream_status_text());
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                h_flex()
                    .id(ElementId::Name(SharedString::new_static(
                        GRPC_STREAM_STATUS_SELECTOR,
                    )))
                    .debug_selector(|| GRPC_STREAM_STATUS_SELECTOR.to_string())
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .flex_none()
                    .min_w_0()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .px(DynamicSpacing::Base12.rems(cx))
                    .py(DynamicSpacing::Base06.rems(cx))
                    .border_b_1()
                    .border_color(cx.theme().colors().border_variant)
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(text).size(LabelSize::Small).color(color)),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.stream.log.clone()))
            .into_any_element()
    }
}

/// Run `change` on the editor if the tab is still open.
fn update(
    this: &WeakEntity<GrpcEditor>,
    cx: &mut AsyncApp,
    change: impl FnOnce(&mut GrpcEditor, &mut Context<GrpcEditor>),
) {
    // An error means the tab closed; the session task goes with it.
    this.update(cx, change).ok();
}

#[cfg(test)]
#[path = "grpc_streaming_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "grpc_streaming_method_tests.rs"]
mod method_tests;

#[cfg(test)]
#[path = "grpc_streaming_batch_tests.rs"]
mod batch_tests;

#[cfg(test)]
#[path = "grpc_streaming_missing_status_tests.rs"]
mod missing_status_tests;
