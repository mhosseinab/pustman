//! Unsaved GraphQL, WebSocket, Socket.IO and gRPC tabs come back after a relaunch of the
//! running app, drafts whole, through the kinds the restore wire registers.

#![allow(clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{GraphQlRequest, GrpcRequest, ItemId, Request, SocketIoRequest, WebSocketRequest};
use gpui::{AppContext as _, TestAppContext};
use pustman::StoreLocation;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::grpc_editor::GrpcEditor;
use request_editor::protocol_drafts::draft_of;
use request_editor::socketio_editor::SocketIoEditor;
use request_editor::websocket_editor::WebSocketEditor;
use storage::LocalStore;
use workspace::{SAVE_DEBOUNCE, Workspace};

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

#[gpui::test]
fn wire_protocol_drafts_restore(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let store = shared_store();
    let graphql: GraphQlRequest = serde_json::from_value(serde_json::json!({
        "id": ItemId::new(), "name": "Graph", "url": "http://example.test/graphql",
        "query": "{ edited }",
    }))
    .expect("the fixture decodes");
    let websocket: WebSocketRequest = serde_json::from_value(serde_json::json!({
        "id": ItemId::new(), "name": "Socket", "url": "ws://example.test/edited",
    }))
    .expect("the fixture decodes");
    let socketio: SocketIoRequest = serde_json::from_value(serde_json::json!({
        "id": ItemId::new(), "name": "Events", "url": "http://example.test/io",
    }))
    .expect("the fixture decodes");
    let grpc: GrpcRequest = serde_json::from_value(serde_json::json!({
        "id": ItemId::new(), "name": "Greeter", "target": "grpc.example.test:50051",
    }))
    .expect("the fixture decodes");

    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store))));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    cx.update(|window, cx| {
        let pane = workspace.read(cx).center_pane().clone();
        let graphql = cx.new(|cx| GraphQlEditor::new(graphql.clone(), window, cx));
        let websocket = cx.new(|cx| WebSocketEditor::new(websocket.clone(), window, cx));
        let socketio = cx.new(|cx| SocketIoEditor::new(socketio.clone(), window, cx));
        let grpc = cx.new(|cx| GrpcEditor::new(grpc.clone(), window, cx));
        pane.update(cx, |pane, cx| {
            pane.add_tab_item(graphql, cx);
            pane.add_tab_item(websocket, cx);
            pane.add_tab_item(socketio, cx);
            pane.add_tab_item(grpc, cx);
        });
    });
    cx.executor()
        .advance_clock(SAVE_DEBOUNCE + Duration::from_millis(100));
    cx.run_until_parked();

    cx.update(|_window, cx| {
        pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store)))
    });
    let (relaunched, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let restored: Vec<Request> = cx.read(|cx| {
        relaunched
            .read(cx)
            .center_pane()
            .read(cx)
            .items()
            .filter_map(|item| draft_of(item, cx))
            .collect()
    });
    assert_eq!(
        restored,
        vec![
            Request::GraphQl(graphql),
            Request::WebSocket(websocket),
            Request::SocketIo(socketio),
            Request::Grpc(grpc),
        ],
        "every protocol tab comes back with its draft, in tab order"
    );
}
