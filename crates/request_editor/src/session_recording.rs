//! What a protocol session leaves behind (PRD §9, REQ-WS-02): one Console entry —
//! `console`'s [`SessionRecorder`] — and one History row with the protocol, target,
//! duration and message counts (sessions get their own row shape).
//!
//! The WebSocket and Socket.IO editors feed every [`SessionEvent`] to a
//! [`SessionRecording`], call [`SessionRecording::publish`] after each, and call
//! [`SessionRecording::finish`] once, when the session ends. The History row exists from
//! the moment the session connects: `publish` inserts it as `open`, saves its
//! counts again at most every [`SAVE_INTERVAL`], and `finish` (or the app quitting)
//! updates that same row with how the session ended. A row a crash left `open` reads
//! `interrupted` after the next start. History keeps counts and sizes only, never a
//! payload; the row goes through the [`RequestClient`]'s [`http_engine::HistoryRecorder`],
//! so it shares the HTTP rows' redaction and retention. A client with no recorder
//! (tests, no store) records nothing.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use api_model::{CloseReason, HttpRequest, SecretValues, SessionEvent};
use console::ConsoleStore;
use console::session_entry::SessionRecorder;
use gpui::{App, AppContext as _, BorrowAppContext as _, Subscription, Task};
use http_engine::{SESSION_OPEN, SessionRow, SessionTotals};

use crate::send::RequestClient;

#[cfg(test)]
#[path = "session_recording_tests.rs"]
mod tests;

/// How often an open session's History row is saved again, at most: a crash
/// loses at most this much of its counts, and no message costs a database write.
pub const SAVE_INTERVAL: Duration = Duration::from_secs(5);

/// One session's Console entry and History row, built as its events arrive.
pub struct SessionRecording {
    console: SessionRecorder,
    protocol: &'static str,
    /// The pre-resolution, HTTP-shaped request the session connected from.
    request: HttpRequest,
    secrets: SecretValues,
    started: Instant,
    totals: SessionTotals,
    /// The folder the session was sent from: its History row keeps it.
    installation_key: Option<String>,
    /// Whether the handshake completed: only a connected session has a live row.
    connected: bool,
    /// The session's History row, once built.
    row: Option<Arc<SessionRow>>,
    /// When the live row was last saved, on the executor's clock.
    last_saved: Option<Instant>,
    /// The counts the app-quit hook saves as the session's final state.
    latest: Arc<Mutex<SessionTotals>>,
    /// Ends the session's row when the app quits while it is open; dropped on finish.
    _on_quit: Option<Subscription>,
}

impl SessionRecording {
    /// A recording of a `protocol` session to `target` (the resolved URL the Console
    /// shows), opened from `request`, redacting with the session's `secrets`.
    pub fn new(
        protocol: &'static str,
        target: &str,
        request: HttpRequest,
        secrets: SecretValues,
    ) -> Self {
        let totals = SessionTotals {
            ended: "error",
            ..SessionTotals::default()
        };
        Self {
            console: SessionRecorder::new(protocol, target, secrets.clone()),
            protocol,
            request,
            secrets,
            started: Instant::now(),
            latest: Arc::new(Mutex::new(totals.clone())),
            totals,
            installation_key: None,
            connected: false,
            row: None,
            last_saved: None,
            _on_quit: None,
        }
    }

    /// This recording, for a session sent from the folder whose installation key is
    /// `installation_key` (`None`: none).
    pub fn recorded_in(self, installation_key: Option<String>) -> Self {
        Self {
            installation_key,
            ..self
        }
    }

    /// Fold one event into the Console entry and the History counts.
    pub fn record(&mut self, event: &SessionEvent) {
        self.console.record(event);
        let totals = &mut self.totals;
        match event {
            SessionEvent::Sent(message) => {
                totals.sent_messages = totals.sent_messages.saturating_add(1);
                totals.sent_bytes = totals.sent_bytes.saturating_add(message.size);
            }
            SessionEvent::Received(message) => {
                totals.received_messages = totals.received_messages.saturating_add(1);
                totals.received_bytes = totals.received_bytes.saturating_add(message.size);
            }
            SessionEvent::Closed { reason } => {
                let (ended, code) = match reason {
                    CloseReason::Client => ("client", None),
                    CloseReason::Server { code, .. } => ("server", *code),
                    CloseReason::Lost => ("lost", None),
                    CloseReason::Refused { status } => ("refused", Some(*status)),
                };
                totals.ended = ended;
                totals.close_code = code;
            }
            SessionEvent::Connected { .. } => {
                self.connected = true;
                totals.ended = SESSION_OPEN;
            }
            SessionEvent::Connecting { .. } | SessionEvent::Error(_) => {}
        }
    }

    /// Show the session as it stands while it is live: the Console entry is added on
    /// the first call and updated in place after; once connected, the History
    /// row is inserted at once and saved again at most every [`SAVE_INTERVAL`].
    pub fn publish(&mut self, cx: &mut App) {
        if cx.try_global::<ConsoleStore>().is_some() {
            self.console.publish(cx);
        }
        if !self.connected || self.totals.ended != SESSION_OPEN {
            return;
        }
        let now = cx.background_executor().now();
        if self
            .last_saved
            .is_some_and(|saved| now.saturating_duration_since(saved) < SAVE_INTERVAL)
        {
            if let Ok(mut latest) = self.latest.lock() {
                *latest = self.totals.clone();
            }
            return;
        }
        let Some(row) = self.row(cx) else {
            return;
        };
        if let Ok(mut latest) = self.latest.lock() {
            *latest = self.totals.clone();
        }
        if self.last_saved.is_none() {
            self._on_quit = Some(self.end_on_quit(row.clone(), cx));
        }
        self.last_saved = Some(now);
        let write = save(row, self.started.elapsed(), self.totals.clone(), cx);
        cx.spawn(async move |cx| {
            write.await;
            // History re-reads when the Console changes: show the stored row now.
            cx.update(|cx| {
                if cx.try_global::<ConsoleStore>().is_some() {
                    cx.update_global::<ConsoleStore, _>(|_, _| {});
                }
            });
        })
        .detach();
    }

    /// The counts the History row will carry.
    pub fn totals(&self) -> &SessionTotals {
        &self.totals
    }

    /// The Console entry as it stands.
    pub fn console_entry(&self) -> &console::ConsoleEntry {
        self.console.entry()
    }

    /// End the session: write its History row's final state on a background task —
    /// updating the live row in place, or inserting the one row of a session that
    /// never connected — then push its Console entry. Consumes the recording — one
    /// entry and one row per session.
    ///
    /// The order is the HTTP send's contract: History re-reads when the Console
    /// changes, so the entry lands only once the row is stored — a panel opened right
    /// after the session already lists it, and its rows never shift under the pointer.
    pub fn finish(mut self, cx: &mut App) {
        if self.totals.ended == SESSION_OPEN {
            // The stream ended with no close: what an unconnected failure records too.
            self.totals.ended = "error";
        }
        let duration = self.started.elapsed();
        let row = self.row(cx);
        let Self {
            console, totals, ..
        } = self;
        let push = move |cx: &mut App| {
            if cx.try_global::<ConsoleStore>().is_some() {
                console.push(cx);
            }
        };
        let Some(row) = row else {
            push(cx);
            return;
        };
        let write = save(row, duration, totals, cx);
        cx.spawn(async move |cx| {
            write.await;
            cx.update(push);
        })
        .detach();
    }

    /// The session's History row, built on first use; `None` with no recorder.
    fn row(&mut self, cx: &App) -> Option<Arc<SessionRow>> {
        if self.row.is_none() {
            let recorder = cx
                .try_global::<RequestClient>()
                .and_then(|client| client.0.read(cx).history().cloned())?;
            self.row = recorder.session_row(
                self.protocol,
                &self.request,
                &self.secrets,
                self.installation_key.clone(),
            );
        }
        self.row.clone()
    }

    /// Quitting the app closes the session from this side: save that as its end, so a
    /// normal quit leaves no `open` row behind.
    fn end_on_quit(&self, row: Arc<SessionRow>, cx: &App) -> Subscription {
        let latest = self.latest.clone();
        let started = self.started;
        cx.on_app_quit(move |cx| {
            let mut totals = latest
                .lock()
                .map(|latest| latest.clone())
                .unwrap_or_default();
            totals.ended = "client";
            save(row.clone(), started.elapsed(), totals, cx)
        })
    }
}

/// Write `row` as `totals` on a background task (ADR-0002: storage is synchronous).
fn save(row: Arc<SessionRow>, duration: Duration, totals: SessionTotals, cx: &App) -> Task<()> {
    cx.background_spawn(async move { row.write(duration, &totals) })
}

#[cfg(test)]
#[path = "session_recording_order_tests.rs"]
mod order_tests;

#[cfg(test)]
#[path = "session_recording_live_tests.rs"]
mod live_tests;
