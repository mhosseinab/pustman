//! A WebSocket or Socket.IO session row reopens in its own editor, idle — the
//! socket is never connected for the user — and an older row recorded without a
//! protocol still opens as an HTTP tab. The rows carry their kind badge.

use std::collections::BTreeMap;

use api_model::{Body, HttpRequest, ItemId, Method};
use gpui::{Entity, TestAppContext, VisualTestContext};
use request_editor::RequestEditor;
use request_editor::socketio_editor::{self, SocketIoEditor};
use request_editor::websocket_editor::{self, ConnectionState, WebSocketEditor};
use serde_json::json;
use storage::HistoryEntry;
use time::OffsetDateTime;
use ui::RequestKind;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::open_entry;

fn recorded_request(url: &str, extra: serde_json::Value) -> serde_json::Value {
    let request = HttpRequest {
        id: ItemId::new(),
        name: String::from("Live feed"),
        method: Method::Get,
        url: url.to_owned(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: api_model::Auth::None,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    };
    let mut document = serde_json::to_value(request).expect("the request serializes");
    if let (Some(fields), Some(extra)) = (document.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            fields.insert(key.clone(), value.clone());
        }
    }
    document
}

fn session_row(protocol: &str, request_json: serde_json::Value) -> HistoryEntry {
    HistoryEntry {
        id: Some(1),
        workspace_id: String::from("workspace-under-test"),
        created_at: OffsetDateTime::now_utc(),
        protocol: protocol.to_owned(),
        method: String::from("GET"),
        target: String::from("wss://feed.test/{{room}}"),
        status: None,
        duration_ms: Some(1200),
        request_json,
        response_summary_json: Some(
            json!({ "session": { "sent_messages": 2, "ended": "client" } }),
        ),
        response_body_prefix: None,
    }
}

fn open_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    draw_window(cx);
    (workspace, cx)
}

fn open(entry: &HistoryEntry, workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| open_entry(entry, workspace, window, cx));
    cx.run_until_parked();
    draw_window(cx);
}

fn active_item<T: 'static>(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<T>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .map(|item| item.to_any_view())
            .and_then(|view| view.downcast::<T>().ok())
    })
}

#[gpui::test]
fn test_a_websocket_row_reopens_as_an_idle_websocket_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = open_window(cx);
    let entry = session_row(
        websocket_editor::PROTOCOL,
        recorded_request(
            "wss://feed.test/{{room}}",
            json!({ "subprotocols": ["graphql-ws"] }),
        ),
    );

    open(&entry, &workspace, cx);

    assert!(active_item::<RequestEditor>(&workspace, cx).is_none());
    let editor = active_item::<WebSocketEditor>(&workspace, cx)
        .expect("a WebSocket row opens in the WebSocket editor");
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.draft().url, "wss://feed.test/{{room}}");
        assert_eq!(
            editor.draft().subprotocols,
            vec![String::from("graphql-ws")]
        );
        assert!(
            matches!(editor.state(), ConnectionState::Idle),
            "History never connects the socket"
        );
    });
}

#[gpui::test]
fn test_a_socketio_row_reopens_as_an_idle_socketio_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = open_window(cx);
    let entry = session_row(
        socketio_editor::PROTOCOL,
        recorded_request(
            "https://chat.test",
            json!({ "path": "/io", "namespace": "/admin", "all_events": true }),
        ),
    );

    open(&entry, &workspace, cx);

    let editor = active_item::<SocketIoEditor>(&workspace, cx)
        .expect("a Socket.IO row opens in the Socket.IO editor");
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.draft().url, "https://chat.test");
        assert_eq!(editor.draft().path, "/io");
        assert_eq!(editor.draft().namespace, "/admin");
        assert!(matches!(editor.state(), ConnectionState::Idle));
    });
}

#[gpui::test]
fn test_an_older_http_row_still_reopens_as_an_http_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = open_window(cx);
    let entry = session_row(
        "http",
        recorded_request("https://api.test/users", json!({})),
    );

    open(&entry, &workspace, cx);

    assert!(active_item::<RequestEditor>(&workspace, cx).is_some());
    assert!(active_item::<WebSocketEditor>(&workspace, cx).is_none());
}

#[test]
fn test_session_rows_get_the_ws_and_sio_badges() {
    // `history_list::row_kind` is `RequestKind::from_history` over the row's columns.
    let websocket = session_row(websocket_editor::PROTOCOL, json!({}));
    let socketio = session_row(socketio_editor::PROTOCOL, json!({}));
    let badge = |entry: &HistoryEntry| {
        RequestKind::from_history(&entry.protocol, &entry.method)
            .label()
            .to_string()
    };
    assert_eq!(badge(&websocket), "WS");
    assert_eq!(badge(&socketio), "SIO");
}
