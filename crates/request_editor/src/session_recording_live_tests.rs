//! A session's History row is written when it connects, saved again at most every
//! `SAVE_INTERVAL` while it is open, and updated in place when it ends — one row per
//! session; a row a previous run left open reads as interrupted after a restart.

use std::path::Path;
use std::sync::{Arc, Mutex};

use api_model::{
    CloseReason, ConnectionDetails, Message, Payload, ProtocolFields, SecretValues, SessionEvent,
    SessionMessageKind,
};
use gpui::{AppContext as _, TestAppContext};
use http_engine::{FakeTransport, HistoryRecorder, HttpClient};
use serde_json::Value;
use storage::{HistoryEntry, LocalStore};
use ui::test_support::init_test;

use super::{SAVE_INTERVAL, SessionRecording};
use crate::send::set_http_client;
use crate::websocket_editor::{fresh_websocket_request, http_shape};

const WORKSPACE: &str = "workspace-under-test";

fn migrated(mut store: LocalStore) -> Arc<Mutex<LocalStore>> {
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn stored_rows(store: &Mutex<LocalStore>) -> Vec<HistoryEntry> {
    store
        .lock()
        .expect("the lock is free")
        .history()
        .search(WORKSPACE, "")
        .expect("the rows list")
}

fn session_of(row: &HistoryEntry) -> Value {
    row.response_summary_json
        .as_ref()
        .and_then(|summary| summary.get("session"))
        .cloned()
        .expect("the row carries the session's counts")
}

fn install(store: &Arc<Mutex<LocalStore>>, cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport)));
    client.update(cx, |client, _| {
        client.set_history(HistoryRecorder::new(store.clone(), WORKSPACE));
    });
    cx.update(init_test);
    cx.update(|cx| {
        console::init(cx);
        set_http_client(client, cx);
    });
}

fn sent(text: &str) -> SessionEvent {
    SessionEvent::Sent(Message {
        at: 0,
        kind: SessionMessageKind::Text,
        payload: Payload::Inline(text.as_bytes().to_vec()),
        size: u64::try_from(text.len()).unwrap_or(u64::MAX),
        fields: ProtocolFields::None,
    })
}

fn connected() -> SessionEvent {
    SessionEvent::Connected {
        details: ConnectionDetails {
            request_headers: Vec::new(),
            response_status: Some(101),
            response_headers: Vec::new(),
            protocol: None,
        },
    }
}

fn recording() -> SessionRecording {
    let mut request = fresh_websocket_request();
    request.url = "ws://127.0.0.1:9/echo".to_string();
    SessionRecording::new(
        "websocket",
        &request.url,
        http_shape(&request),
        SecretValues::new(),
    )
}

/// Feed `event` the way the editors do: record, then publish.
fn feed(recording: &mut SessionRecording, event: SessionEvent, cx: &mut TestAppContext) {
    recording.record(&event);
    cx.update(|cx| recording.publish(cx));
    cx.run_until_parked();
}

#[gpui::test]
async fn test_session_row_exists_right_after_connect_before_any_close(cx: &mut TestAppContext) {
    let store = migrated(LocalStore::open_in_memory().expect("the store opens"));
    install(&store, cx);
    let mut recording = recording();
    feed(&mut recording, connected(), cx);

    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1, "the connected session already has its row");
    assert_eq!(rows[0].protocol, "websocket");
    assert_eq!(rows[0].target, "ws://127.0.0.1:9/echo");
    assert_eq!(session_of(&rows[0])["ended"], "open");
}

#[gpui::test]
async fn test_open_session_counts_are_saved_at_most_every_interval(cx: &mut TestAppContext) {
    let store = migrated(LocalStore::open_in_memory().expect("the store opens"));
    install(&store, cx);
    let mut recording = recording();
    feed(&mut recording, connected(), cx);
    feed(&mut recording, sent("hello"), cx);
    assert_eq!(
        session_of(&stored_rows(&store)[0])["sent_messages"],
        0,
        "a message inside the interval costs no write"
    );

    cx.executor().advance_clock(SAVE_INTERVAL);
    feed(&mut recording, sent("again"), cx);
    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1, "a save updates the one row");
    assert_eq!(session_of(&rows[0])["sent_messages"], 2);
    assert_eq!(session_of(&rows[0])["sent_bytes"], 10);
    assert_eq!(session_of(&rows[0])["ended"], "open");
}

#[gpui::test]
async fn test_session_finish_updates_its_live_row_in_place(cx: &mut TestAppContext) {
    let store = migrated(LocalStore::open_in_memory().expect("the store opens"));
    install(&store, cx);
    let mut recording = recording();
    feed(&mut recording, connected(), cx);
    feed(&mut recording, sent("hello"), cx);
    feed(
        &mut recording,
        SessionEvent::Closed {
            reason: CloseReason::Server {
                code: Some(1000),
                reason: String::new(),
            },
        },
        cx,
    );
    cx.update(|cx| recording.finish(cx));
    cx.run_until_parked();

    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1, "finishing never inserts a second row");
    let session = session_of(&rows[0]);
    assert_eq!(session["ended"], "server");
    assert_eq!(session["close_code"], 1000);
    assert_eq!(session["sent_messages"], 1);
}

#[gpui::test]
async fn test_open_row_from_a_previous_run_reads_interrupted_after_restart(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("pustman.db");
    let store = migrated(LocalStore::open(&path).expect("the store opens"));
    install(&store, cx);
    let mut recording = recording();
    feed(&mut recording, connected(), cx);
    // The app dies here: no finish, no quit hook.
    drop(recording);

    let restarted = reopen(&path);
    let marked = restarted
        .lock()
        .expect("the lock is free")
        .history()
        .mark_open_sessions_interrupted()
        .expect("the startup mark runs");
    assert_eq!(marked, 1);
    let rows = stored_rows(&restarted);
    assert_eq!(rows.len(), 1);
    assert_eq!(session_of(&rows[0])["ended"], "interrupted");
}

fn reopen(path: &Path) -> Arc<Mutex<LocalStore>> {
    migrated(LocalStore::open(path).expect("the store reopens"))
}

#[gpui::test]
async fn test_refused_attempt_still_writes_one_row_at_once(cx: &mut TestAppContext) {
    let store = migrated(LocalStore::open_in_memory().expect("the store opens"));
    install(&store, cx);
    let mut recording = recording();
    feed(
        &mut recording,
        SessionEvent::Closed {
            reason: CloseReason::Refused { status: 403 },
        },
        cx,
    );
    assert!(
        stored_rows(&store).is_empty(),
        "no row before the attempt ends"
    );
    cx.update(|cx| recording.finish(cx));
    cx.run_until_parked();

    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1);
    assert_eq!(session_of(&rows[0])["ended"], "refused");
    assert_eq!(session_of(&rows[0])["close_code"], 403);
}
