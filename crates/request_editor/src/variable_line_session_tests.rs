//! GraphQL, WebSocket and Socket.IO tabs show the same variable line as an HTTP
//! tab — one shared implementation — naming the active environment they were given and
//! reading the fields only they send (a query, a namespace). Every value here is fake.

use api_model::{Variable, VariableKind};
use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::{EntryState, VariableLineHost};
use crate::graphql_editor::{GraphQlEditor, fresh_graphql_request};
use crate::socketio_editor::{SocketIoEditor, fresh_socketio_request};
use crate::websocket_editor::{WebSocketEditor, fresh_websocket_request};

fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: String::from("host"),
            value: Some(String::from("echo.example.test")),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: Default::default(),
        }],
    );
    scopes
}

fn init(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
}

fn state_of<T: VariableLineHost>(
    editor: &Entity<T>,
    cx: &mut VisualTestContext,
    name: &str,
) -> EntryState {
    editor.read_with(cx, |editor, _| {
        editor
            .line()
            .entries()
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.state.clone())
            .unwrap_or_else(|| panic!("{name} is on the line"))
    })
}

fn resolved_in_development() -> EntryState {
    EntryState::Resolved {
        shown: String::from("echo.example.test"),
        source: String::from("Source: Development"),
        secret: false,
    }
}

#[gpui::test]
fn test_a_websocket_tab_shows_the_variable_line_with_the_environment_name(cx: &mut TestAppContext) {
    init(cx);
    let mut request = fresh_websocket_request();
    request.url = String::from("wss://{{host}}/socket");
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request, window, cx));
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes(), cx);
            editor.set_environment_name(Some(String::from("Development")), cx);
        })
    });
    draw_window(cx);

    assert_eq!(state_of(&editor, cx, "host"), resolved_in_development());
}

#[gpui::test]
fn test_a_socketio_tab_line_reads_its_namespace(cx: &mut TestAppContext) {
    init(cx);
    let mut request = fresh_socketio_request();
    request.url = String::from("https://{{host}}");
    request.namespace = String::from("/{{room}}");
    let (editor, cx) = cx.add_window_view(|window, cx| SocketIoEditor::new(request, window, cx));
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes(), cx);
            editor.set_environment_name(Some(String::from("Development")), cx);
        })
    });
    draw_window(cx);

    assert_eq!(state_of(&editor, cx, "host"), resolved_in_development());
    match state_of(&editor, cx, "room") {
        EntryState::Unresolved { message, .. } => {
            assert_eq!(message, "is not defined in Development.")
        }
        other => panic!("room is unresolved, got {other:?}"),
    }
}

#[gpui::test]
fn test_a_graphql_tab_line_reads_its_query(cx: &mut TestAppContext) {
    init(cx);
    let mut request = fresh_graphql_request();
    request.url = String::from("https://{{host}}/graphql");
    request.query = String::from("{ user(id: \"{{user_id}}\") { name } }");
    let (editor, cx) = cx.add_window_view(|window, cx| GraphQlEditor::new(request, window, cx));
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes(), cx);
            editor.set_environment_name(Some(String::from("Development")), cx);
        })
    });
    draw_window(cx);

    assert_eq!(state_of(&editor, cx, "host"), resolved_in_development());
    assert!(
        matches!(
            state_of(&editor, cx, "user_id"),
            EntryState::Unresolved { .. }
        ),
        "a name only the query uses is on the line"
    );
}
