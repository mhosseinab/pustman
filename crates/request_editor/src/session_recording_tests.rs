//! A session's one History row and Console entry.

use std::sync::{Arc, Mutex};

use api_model::{
    CloseReason, ConnectionDetails, Message, Payload, ProtocolFields, SecretValues, SessionEvent,
    SessionMessageKind,
};
use gpui::{AppContext as _, TestAppContext};
use http_engine::{FakeTransport, HistoryRecorder, HttpClient};
use storage::{HistoryEntry, LocalStore};
use ui::test_support::init_test;

use super::SessionRecording;
use crate::send::set_http_client;
use crate::websocket_editor::{fresh_websocket_request, http_shape};

const WORKSPACE: &str = "workspace-under-test";

/// An obviously-fake payload that must never reach the History table.
const PAYLOAD_CANARY: &str = "payload-canary-not-a-real-secret-7731";

fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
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

/// The app's client with a history recorder on `store`, and the Console.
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

fn message(text: &str, fields: ProtocolFields) -> Message {
    Message {
        at: 0,
        kind: SessionMessageKind::Text,
        payload: Payload::Inline(text.as_bytes().to_vec()),
        size: u64::try_from(text.len()).unwrap_or(u64::MAX),
        fields,
    }
}

fn recording(protocol: &'static str, url: &str) -> SessionRecording {
    let mut request = fresh_websocket_request();
    request.url = url.to_string();
    SessionRecording::new(protocol, url, http_shape(&request), SecretValues::new())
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

#[gpui::test]
async fn websocket_session_writes_one_history_row(cx: &mut TestAppContext) {
    let store = open_store();
    install(&store, cx);
    let mut recording = recording("websocket", "ws://127.0.0.1:9/echo");
    recording.record(&connected());
    recording.record(&SessionEvent::Sent(message("hello", ProtocolFields::None)));
    recording.record(&SessionEvent::Received(message(
        "hello",
        ProtocolFields::None,
    )));
    recording.record(&SessionEvent::Closed {
        reason: CloseReason::Client,
    });
    cx.update(|cx| recording.finish(cx));
    cx.run_until_parked();

    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1, "a session leaves exactly one row");
    let row = &rows[0];
    assert_eq!(row.protocol, "websocket");
    assert_eq!(row.target, "ws://127.0.0.1:9/echo");
    assert!(
        row.duration_ms.is_some(),
        "the row has the session's duration"
    );
    let session = row
        .response_summary_json
        .as_ref()
        .and_then(|summary| summary.get("session"))
        .expect("the row carries the session's counts");
    assert_eq!(session["sent_messages"], 1);
    assert_eq!(session["received_messages"], 1);
    assert_eq!(session["sent_bytes"], 5);
    assert_eq!(session["ended"], "client");
    let reopened: api_model::HttpRequest = serde_json::from_value(row.request_json.clone())
        .expect("the row reopens as the request it connected from");
    assert_eq!(reopened.url, "ws://127.0.0.1:9/echo");

    let console = cx.update(|cx| cx.global::<console::ConsoleStore>().len());
    assert_eq!(console, 1, "the session leaves one Console entry too");
}

#[gpui::test]
async fn socketio_session_console_entry_has_counts(cx: &mut TestAppContext) {
    let store = open_store();
    install(&store, cx);
    let mut recording = recording("socketio", "http://127.0.0.1:9/");
    let emit = || ProtocolFields::SocketIo {
        event: "chat".to_string(),
        ack_id: None,
    };
    recording.record(&connected());
    recording.record(&SessionEvent::Sent(message("one", emit())));
    recording.record(&SessionEvent::Sent(message("two", emit())));
    recording.record(&SessionEvent::Received(message("three", emit())));
    recording.record(&SessionEvent::Closed {
        reason: CloseReason::Server {
            code: None,
            reason: "io server disconnect".to_string(),
        },
    });

    let entry = recording.console_entry();
    assert_eq!(entry.protocol, "socketio");
    assert!(
        entry.raw_response.contains("Sent: 2 messages, 6 bytes"),
        "the entry counts what was sent"
    );
    assert!(
        entry.raw_response.contains("Received: 1 message, 5 bytes"),
        "the entry counts what was received"
    );
    cx.update(|cx| recording.finish(cx));
    cx.run_until_parked();
    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].protocol, "socketio");
}

#[gpui::test]
async fn history_never_contains_payloads(cx: &mut TestAppContext) {
    let store = open_store();
    install(&store, cx);
    let mut recording = recording("websocket", "ws://127.0.0.1:9/echo");
    recording.record(&connected());
    recording.record(&SessionEvent::Sent(message(
        PAYLOAD_CANARY,
        ProtocolFields::None,
    )));
    recording.record(&SessionEvent::Received(message(
        PAYLOAD_CANARY,
        ProtocolFields::None,
    )));
    recording.record(&SessionEvent::Closed {
        reason: CloseReason::Server {
            code: Some(1000),
            reason: PAYLOAD_CANARY.to_string(),
        },
    });
    cx.update(|cx| recording.finish(cx));
    cx.run_until_parked();

    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert!(row.response_body_prefix.is_none(), "no body is kept");
    let stored = format!(
        "{} {} {} {}",
        row.target,
        row.method,
        row.request_json,
        row.response_summary_json
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default()
    );
    assert!(
        !stored.contains(PAYLOAD_CANARY),
        "neither a message nor the close reason reaches History"
    );
}
