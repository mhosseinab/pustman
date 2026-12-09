//! Event-stream mode (REQ-SSE-01): a `text/event-stream` response is not a body to
//! show once but a live session. The response viewer swaps its Body pane for this view,
//! which reads the response's [`EventStream`] into a [`SessionStore`] and shows it as the
//! Message log ([`SessionLog`], with its toolbar), under a status line that reads
//! "Streaming…" with a Stop button until the stream closes, then says how it closed.
//!
//! The reading runs on a stored [`Task`]: dropping the view drops the task, and its
//! release stops the stream, so the connection never outlives the view that shows it.
//! The parser's dropped-input notices (`SessionEvent::Error`) are rows of the log like
//! any other event.
//!
//! `Decision:` Stop is `request::Cancel` ("Cancels the in-flight request or session"),
//! handled on this view's key context: with the stream open it stops it, otherwise the
//! action keeps bubbling to the request editor. The button dispatches it on this view's
//! focus handle, so a click and Escape inside the view take the same path. The request
//! editor's own Cancel only acts while a send is in flight, which is over once the
//! stream's response has arrived.
//!
//! `Decision:` the store masks with an empty [`SecretValues`]: a `Response` carries no
//! secrets of its send, and the Body pane shows a plain response as it arrived too.
//!
//! `Decision:` each event is redacted (and, over 1 MB, spilled) by
//! [`SessionStore::prepare`] on the tokio runtime, then stored by
//! [`SessionStore::push_prepared`] on the foreground: the store is an entity, which a
//! task cannot hold across an await. A failed spill is shown as an error row in the log
//! and as a toast, and the stream keeps going.
//!
//! `Decision:` the tokio side reads and prepares; the foreground stores whatever is ready
//! in one batch (at most [`BATCH`]) with one store notification. Per-event hand-offs
//! cost a foreground wake-up and a log update each, and 10,000 events took minutes in
//! the test that now takes about a second. The hand-off channel holds at most [`BATCH`]
//! events, so a reader faster than the foreground waits, and the stream's own byte
//! budget holds the server back (`http_engine::event_stream`).
//!
//! `Decision:` the hand-off is bounded by bytes too: at most [`MAX_IN_FLIGHT_BYTES`]
//! (8 MiB) of prepared payloads wait between the reader and the store, plus one event, so
//! a stalled foreground never holds 256 messages of up to 1 MB each. A spilled message
//! counts its in-memory preview only. The reader waits for the foreground to store a
//! batch before it prepares more. The store's own, store-wide budget is #341.
//!
//! `Decision:` [`ResponseView::set_response`](crate::ResponseView::set_response) has no
//! window, and the log's search field needs one. The log is built windowless with the
//! view, so events land from the first one; its search field is mounted
//! ([`SessionLog::new_in`]'s second half) in a callback the first frame defers, which
//! also keeps the window for the toast. Nothing is created during render itself.

use api_model::{CloseReason, SecretValues, SessionError, SessionEvent};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Poll;

use futures::channel::mpsc;
use futures::task::AtomicWaker;
use futures::{SinkExt as _, StreamExt as _};
use gpui::{
    AnyWindowHandle, AsyncApp, Context, ElementId, Entity, FocusHandle, Focusable, Role, Task,
    WeakEntity, Window,
};
use gpui_tokio::Tokio;
use http_engine::event_stream::EventStream;
use pustman_actions::request::Cancel;
use ui::prelude::*;

use crate::child_id;
use crate::save_body::show_toast;
use crate::session_log::SessionLog;
use crate::session_store::{PREVIEW_LEN, PreparedEvent, SPILL_THRESHOLD, SessionStore};

/// The debug selector of the stream's status line; the text rides on a second selector
/// (`{STREAM_STATUS_SELECTOR}-{text}`) so a test reads what it says.
pub const STREAM_STATUS_SELECTOR: &str = "event-stream-status";

/// The debug selector of the Stop button.
pub const STOP_BUTTON_SELECTOR: &str = "event-stream-stop";

/// The most prepared events that wait for the foreground, and the most it stores at once.
const BATCH: usize = 256;

/// The most prepared payload bytes that wait for the foreground ([`InFlight`]).
pub(crate) const MAX_IN_FLIGHT_BYTES: usize = 8 * 1024 * 1024;

/// What the status line says while the stream is open.
pub const STREAMING_TEXT: &str = "Streaming…";

/// Where the stream is in its life.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamState {
    Streaming,
    Closed(CloseReason),
}

/// An event-stream response as a live Message log with a Stop control.
pub struct EventStreamView {
    focus_handle: FocusHandle,
    stop_focus: FocusHandle,
    base: ElementId,
    stream: EventStream,
    store: Entity<SessionStore>,
    log: Entity<SessionLog>,
    state: StreamState,
    /// The window the view is shown in, for toasts; known after the first frame.
    window: Option<AnyWindowHandle>,
    /// When the view started reading, for the stream's duration once it closes.
    opened_at: std::time::Instant,
    /// Spill failures that arrived before the first frame, shown once the window is
    /// known rather than dropped.
    unshown_failures: Vec<String>,
    /// The tokio side reads and prepares the events; the foreground side stores them.
    /// Dropping either ends the feed.
    _read: Task<anyhow::Result<()>>,
    _feed: Task<()>,
}

impl EventStreamView {
    /// Start reading `stream` into a new log.
    pub fn new(stream: EventStream, cx: &mut Context<Self>) -> Self {
        let store = cx.new(|_| SessionStore::new(SecretValues::new()));
        let log = cx.new(|cx| SessionLog::new(store.clone(), cx));
        let (sender, receiver) = mpsc::channel(BATCH);
        let in_flight = Arc::new(InFlight::default());
        let read = Tokio::spawn_result(cx, {
            let stream = stream.clone();
            let secrets = store.read(cx).secrets();
            let in_flight = Arc::clone(&in_flight);
            async move {
                read(stream, secrets, sender, &in_flight).await;
                Ok(())
            }
        });
        let feed = cx.spawn(async move |view, cx| feed(view, receiver, &in_flight, cx).await);
        // The connection goes with the view, whichever clone of the response lives on.
        cx.on_release(|view, _cx| view.stream.stop()).detach();
        Self {
            focus_handle: cx.focus_handle(),
            stop_focus: cx.focus_handle().tab_stop(true),
            base: ElementId::from(("event-stream", cx.entity_id())),
            stream,
            store,
            log,
            state: StreamState::Streaming,
            window: None,
            unshown_failures: Vec::new(),
            opened_at: cx.background_executor().now(),
            _read: read,
            _feed: feed,
        }
    }

    pub fn log(&self) -> &Entity<SessionLog> {
        &self.log
    }

    pub fn state(&self) -> &StreamState {
        &self.state
    }

    /// What the status line says: [`STREAMING_TEXT`], then how the stream closed.
    pub fn status_text(&self) -> String {
        match &self.state {
            StreamState::Streaming => STREAMING_TEXT.to_owned(),
            StreamState::Closed(reason) => close_text(reason),
        }
    }

    /// `request::Cancel`: stop the open stream; with none open the action is not ours.
    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.state != StreamState::Streaming || self.stream.is_stopped() {
            cx.propagate();
            return;
        }
        self.stream.stop();
        // The Stop button goes with the stream: the keyboard lands on the log.
        if self.stop_focus.is_focused(window) {
            let log_focus = self.log.read(cx).focus_handle(cx);
            window.focus(&log_focus, cx);
        }
        cx.notify();
    }

    /// Store a batch of prepared events with one notification, and take in what they
    /// say about the stream: its close, and any spill that failed.
    fn store_batch(&mut self, batch: Vec<Prepared>, cx: &mut Context<Self>) {
        let mut closed = None;
        let mut failures = Vec::new();
        self.store.update(cx, |store, cx| {
            for prepared in batch {
                if let Some(reason) = prepared.closed {
                    closed = Some(reason);
                }
                failures.extend(prepared.spill_failure);
                store.push_prepared(prepared.event);
            }
            cx.notify();
        });
        match self.window {
            Some(window) => {
                for message in failures {
                    show_toast(window, message, Severity::Error, cx);
                }
            }
            None => self.unshown_failures.extend(failures),
        }
        if let Some(reason) = closed {
            self.close(reason, cx);
        }
    }

    /// The reader is gone. A stream it did not see close is lost to the view.
    fn reader_ended(&mut self, cx: &mut Context<Self>) {
        if self.state == StreamState::Streaming {
            self.stream.stop();
            self.close(CloseReason::Lost, cx);
        }
    }

    /// The stream is over: say why, and tell the host how long it ran and how many
    /// bytes it carried, which the response's status line could not know when it
    /// arrived.
    fn close(&mut self, reason: CloseReason, cx: &mut Context<Self>) {
        if self.state == StreamState::Streaming {
            let raw = self.stream.raw();
            let received = raw
                .dropped
                .saturating_add(u64::try_from(raw.bytes.len()).unwrap_or(u64::MAX));
            let elapsed = cx
                .background_executor()
                .now()
                .saturating_duration_since(self.opened_at);
            cx.emit(StreamClosed { elapsed, received });
        }
        self.state = StreamState::Closed(reason);
        cx.notify();
    }

    /// The first frame's deferred half of [`SessionLog::new_in`] (module docs).
    fn mount(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let window_handle = window.window_handle();
        self.window = Some(window_handle);
        for message in std::mem::take(&mut self.unshown_failures) {
            show_toast(window_handle, message, Severity::Error, cx);
        }
        self.log.update(cx, |log, cx| {
            if log.search_input().is_none() {
                log.mount_search(window, cx);
            }
        });
    }

    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.status_text();
        let (icon, color) = match &self.state {
            StreamState::Streaming => (IconName::LoaderCircle, Color::Accent),
            StreamState::Closed(CloseReason::Lost) => (IconName::CircleAlert, Color::Warning),
            StreamState::Closed(_) => (IconName::CircleCheck, Color::Muted),
        };
        let text_selector = format!("{STREAM_STATUS_SELECTOR}-{text}");
        let label = SharedString::from(text);
        h_flex()
            .w_full()
            .min_w_0()
            .gap(DynamicSpacing::Base04.rems(cx))
            .py(DynamicSpacing::Base02.rems(cx))
            .child(
                h_flex()
                    .id(child_id(&self.base, "status"))
                    .debug_selector(|| STREAM_STATUS_SELECTOR.to_owned())
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .flex_1()
                    .min_w_0()
                    .gap(DynamicSpacing::Base02.rems(cx))
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(
                        div().min_w_0().debug_selector(move || text_selector).child(
                            Label::new(label)
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    ),
            )
            .when(self.state == StreamState::Streaming, |row| {
                let focus_handle = self.focus_handle.clone();
                row.child(
                    div()
                        .debug_selector(|| STOP_BUTTON_SELECTOR.to_owned())
                        .child(
                            Button::new(child_id(&self.base, "stop"), "Stop")
                                .style(ButtonStyle::Outlined)
                                .size(ButtonSize::Compact)
                                .focus_handle(self.stop_focus.clone())
                                .tooltip(Tooltip::for_action("Stop the event stream", &Cancel))
                                .on_click(move |_event, window, cx| {
                                    focus_handle.dispatch_action(&Cancel, window, cx);
                                }),
                        ),
                )
            })
            .into_any_element()
    }
}

impl Focusable for EventStreamView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The stream closed after `elapsed`, having carried `received` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamClosed {
    pub elapsed: std::time::Duration,
    pub received: u64,
}

impl gpui::EventEmitter<StreamClosed> for EventStreamView {}

impl Render for EventStreamView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.window.is_none() {
            // Deferred, so the field is built after this frame, never during it; a
            // second frame before it runs finds the field mounted and does nothing.
            cx.defer_in(window, |view, window, cx| view.mount(window, cx));
        }
        v_flex()
            .id(self.base.clone())
            .size_full()
            .min_h_0()
            .min_w_0()
            .key_context("EventStream")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::cancel))
            .child(self.render_status(cx))
            .child(v_flex().flex_1().min_h_0().child(self.log.clone()))
    }
}

/// One event ready for the store, with what the view needs to know about it.
struct Prepared {
    event: PreparedEvent,
    /// The payload bytes it holds in memory, counted against [`MAX_IN_FLIGHT_BYTES`].
    len: usize,
    /// The event closed the stream, for this reason.
    closed: Option<CloseReason>,
    /// The event stands in for a message whose spill failed; this is what the toast says.
    spill_failure: Option<String>,
}

/// Read every event of `stream` and prepare it for the store, until the stream closes or
/// the view stops listening. Runs on the tokio runtime, where the spills happen.
async fn read(
    stream: EventStream,
    secrets: SecretValues,
    mut sender: mpsc::Sender<Prepared>,
    in_flight: &InFlight,
) {
    while let Some(event) = stream.next().await {
        let closed = match &event {
            SessionEvent::Closed { reason } => Some(reason.clone()),
            _ => None,
        };
        let len = held_len(&event);
        let prepared = match SessionStore::prepare(event, &secrets).await {
            Ok(event) => Prepared {
                event,
                len,
                closed,
                spill_failure: None,
            },
            Err(error) => {
                let message = format!(
                    "A message over 1 MB could not be kept in the log ({error}). It was left \
                     out; the stream goes on."
                );
                let notice = SessionEvent::Error(SessionError {
                    message: message.clone(),
                });
                match SessionStore::prepare(notice, &secrets).await {
                    Ok(event) => Prepared {
                        event,
                        len: 0,
                        closed,
                        spill_failure: Some(message),
                    },
                    // An error row holds no payload, so it never spills: unreachable in
                    // practice, and the stream goes on either way.
                    Err(_) => continue,
                }
            }
        };
        in_flight.reserve(prepared.len).await;
        if sender.send(prepared).await.is_err() {
            return;
        }
    }
}

/// The payload bytes `event` keeps in memory once prepared: all of an inline payload,
/// only the preview of one that will be spilled.
fn held_len(event: &SessionEvent) -> usize {
    match event {
        SessionEvent::Sent(message) | SessionEvent::Received(message) => {
            let len = message.payload.bytes().len();
            if len > SPILL_THRESHOLD {
                PREVIEW_LEN
            } else {
                len
            }
        }
        _ => 0,
    }
}

/// The prepared payload bytes between the reader and the store, and the reader's wake-up
/// for when the foreground stores some.
#[derive(Default)]
pub(crate) struct InFlight {
    bytes: AtomicUsize,
    stored: AtomicWaker,
}

impl InFlight {
    /// Wait until `len` more bytes fit under [`MAX_IN_FLIGHT_BYTES`] — or nothing is in
    /// flight, so a message bigger than the budget still passes — then count them.
    pub(crate) async fn reserve(&self, len: usize) {
        futures::future::poll_fn(|cx| {
            // Registered before the check, so a release between the two still wakes us.
            self.stored.register(cx.waker());
            let bytes = self.bytes.load(Ordering::Acquire);
            if bytes == 0 || bytes.saturating_add(len) <= MAX_IN_FLIGHT_BYTES {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        self.bytes.fetch_add(len, Ordering::AcqRel);
    }

    /// `len` bytes reached the store.
    pub(crate) fn release(&self, len: usize) {
        // Only bytes `reserve` counted are released, so this never wraps.
        self.bytes.fetch_sub(len, Ordering::AcqRel);
        self.stored.wake();
    }
}

/// Store what [`read`] prepared, a batch per wake-up: every event that is ready lands
/// with one store notification, so a fast stream costs a frame per batch, not per event.
async fn feed(
    view: WeakEntity<EventStreamView>,
    mut receiver: mpsc::Receiver<Prepared>,
    in_flight: &InFlight,
    cx: &mut AsyncApp,
) {
    while let Some(first) = receiver.next().await {
        let mut batch = vec![first];
        while batch.len() < BATCH {
            match receiver.try_recv() {
                Ok(prepared) => batch.push(prepared),
                // Nothing more ready yet, or the reader is done: store what came.
                Err(_) => break,
            }
        }
        let len = batch.iter().map(|prepared| prepared.len).sum();
        if view
            .update(cx, |view, cx| view.store_batch(batch, cx))
            .is_err()
        {
            return;
        }
        in_flight.release(len);
    }
    // The stream always ends with its close; a reader that ended without one went away.
    if view.update(cx, |view, cx| view.reader_ended(cx)).is_err() {
        // Handled: the view went first, and the stream with it.
    }
}

/// How the stream ended, as the status line says it.
fn close_text(reason: &CloseReason) -> String {
    match reason {
        CloseReason::Client => "Stopped".to_owned(),
        CloseReason::Lost => "Connection lost".to_owned(),
        CloseReason::Refused { status } => format!("Refused (HTTP {status})"),
        CloseReason::Server { reason, .. } if reason.is_empty() => {
            "Closed by the server".to_owned()
        }
        CloseReason::Server { reason, .. } => format!(
            "Closed by the server: {}",
            reason.replace(['\n', '\r'], " ")
        ),
    }
}

#[cfg(test)]
#[path = "event_stream_view_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "event_stream_view_unshown_tests.rs"]
mod unshown_tests;

#[cfg(test)]
#[path = "event_stream_view_metrics_tests.rs"]
mod metrics_tests;

#[cfg(test)]
#[path = "event_stream_view_lost_tests.rs"]
mod lost_tests;
