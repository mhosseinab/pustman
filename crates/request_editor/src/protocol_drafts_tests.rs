//! Every request kind's unsaved draft survives a restart through the one draft path
//!, and the stored draft never carries a secret variable's value.

use std::collections::BTreeMap;

use api_model::{
    Auth, GraphQlRequest, GrpcRequest, ItemId, Request, SocketIoRequest, Variable, VariableKind,
    WebSocketRequest,
};
use gpui::{App, TestAppContext};
use ui::test_support::init_test;
use variables::{ScopeKind, ScopeStack};
use workspace::{ItemHandle, Workspace};

use super::{draft_of, editor_for, restore_item_kind};
use crate::graphql_editor::GraphQlEditor;
use crate::grpc_editor::GrpcEditor;
use crate::socketio_editor::SocketIoEditor;
use crate::websocket_editor::WebSocketEditor;

const FAKE_SECRET: &str = "token-REDACTED-example-s83";
const REFERENCE: &str = "{{token}}";

fn decode<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).expect("the fixture decodes")
}

fn header() -> serde_json::Value {
    serde_json::json!([{ "key": "Authorization", "value": REFERENCE }])
}

/// One edited draft of every kind with a draft, each carrying a `{{token}}` reference.
fn drafts() -> Vec<Request> {
    vec![
        Request::Http(decode(serde_json::json!({
            "id": ItemId::new(), "name": "Users", "method": "GET",
            "url": "http://example.test/edited", "headers": header(),
        }))),
        Request::GraphQl(GraphQlRequest {
            id: ItemId::new(),
            name: String::from("Graph"),
            url: String::from("http://example.test/graphql"),
            headers: decode(header()),
            auth: Auth::None,
            query: String::from("{ users { id } }"),
            variables: String::new(),
            operation_name: None,
            settings: None,
            extra: BTreeMap::new(),
        }),
        Request::WebSocket(decode::<WebSocketRequest>(serde_json::json!({
            "id": ItemId::new(), "name": "Socket",
            "url": "ws://example.test/edited", "headers": header(),
        }))),
        Request::SocketIo(decode::<SocketIoRequest>(serde_json::json!({
            "id": ItemId::new(), "name": "Events",
            "url": "http://example.test/io", "headers": header(),
        }))),
        Request::Grpc(decode::<GrpcRequest>(serde_json::json!({
            "id": ItemId::new(), "name": "Greeter",
            "target": "grpc.example.test:50051", "metadata": header(),
        }))),
    ]
}

fn request_id(request: &Request) -> String {
    match request {
        Request::Http(request) => request.id.to_string(),
        Request::GraphQl(request) => request.id.to_string(),
        Request::WebSocket(request) => request.id.to_string(),
        Request::SocketIo(request) => request.id.to_string(),
        Request::Grpc(request) => request.id.to_string(),
        Request::Unsupported(_) => String::new(),
    }
}

fn secret_scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: String::from("token"),
            value: Some(String::from(FAKE_SECRET)),
            kind: VariableKind::Secret,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
    );
    scopes
}

/// Give a session or GraphQL tab scopes that resolve `{{token}}` to the secret.
fn resolve_secret(item: &dyn ItemHandle, cx: &mut App) {
    let view = item.to_any_view();
    if let Ok(editor) = view.clone().downcast::<GraphQlEditor>() {
        editor.update(cx, |editor, cx| editor.set_scopes(secret_scopes(), cx));
    } else if let Ok(editor) = view.clone().downcast::<WebSocketEditor>() {
        editor.update(cx, |editor, cx| editor.set_scopes(secret_scopes(), cx));
    } else if let Ok(editor) = view.clone().downcast::<SocketIoEditor>() {
        editor.update(cx, |editor, cx| editor.set_scopes(secret_scopes(), cx));
    } else if let Ok(editor) = view.downcast::<GrpcEditor>() {
        editor.update(cx, |editor, cx| editor.set_scopes(secret_scopes(), cx));
    }
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
}

#[gpui::test]
fn test_each_protocol_draft_restores_after_restart(cx: &mut TestAppContext) {
    setup(cx);
    let (_workspace, cx) = cx.add_window_view(Workspace::new);
    for request in drafts() {
        let item_id = request_id(&request);
        let stored = cx.update(|window, cx| {
            editor_for(request.clone(), window, cx)
                .expect("every kind with a draft has an editor")
                .serialize_draft(cx)
        });
        assert!(stored.is_some(), "{item_id}: the tab writes a draft");
        // A restart: a fresh factory rebuilds the tab from the stored draft alone.
        let restored = cx.update(|window, cx| {
            restore_item_kind()(&item_id, stored, window, cx).and_then(|item| draft_of(&*item, cx))
        });
        assert_eq!(
            restored,
            Some(request),
            "the draft comes back whole, as its own kind"
        );
    }
}

#[gpui::test]
fn test_draft_store_holds_no_secret_values(cx: &mut TestAppContext) {
    setup(cx);
    let (_workspace, cx) = cx.add_window_view(Workspace::new);
    for request in drafts() {
        let item_id = request_id(&request);
        let stored = cx.update(|window, cx| {
            let item = editor_for(request, window, cx).expect("an editor");
            resolve_secret(&*item, cx);
            item.serialize_draft(cx)
        });
        let stored = stored.expect("the tab writes a draft");
        assert!(
            stored.contains(REFERENCE),
            "{item_id}: the draft keeps the reference"
        );
        assert!(
            !stored.contains(FAKE_SECRET),
            "{item_id}: the secret's value never reaches the draft store"
        );
    }
}
