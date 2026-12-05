//! Session edge cases found in the real app — a refused upgrade, an invalid URL
//! and an unset variable — for WebSocket and Socket.IO tabs alike.

use std::collections::BTreeMap;

use api_model::{
    Auth, CloseReason, ItemId, SessionEvent, Variable, VariableKind, WebSocketRequest,
};
use console::ConsoleStore;
use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::{ConnectionState, WebSocketEditor};
use crate::socketio_editor::{SocketIoEditor, fresh_socketio_request};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

/// A server that answers every upgrade with `200 OK` and a long, many-line HTML page,
/// as a plain web server does.
fn refusing_server(runtime: &tokio::runtime::Runtime) -> String {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    runtime.spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = [0_u8; 4096];
            if stream.read(&mut buffer).await.is_err() {
                continue;
            }
            let body = format!(
                "<!doctype html>\n<html>\n<head><title>Example</title></head>\n<body>\n{}</body>\n</html>\n",
                "<p>This domain is for use in documentation examples.</p>\n".repeat(12)
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            if stream.write_all(response.as_bytes()).await.is_err() {
                continue;
            }
        }
    });
    format!("ws://{address}/")
}

fn init(runtime: &tokio::runtime::Runtime, cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
}

fn websocket_tab<'a>(
    runtime: &tokio::runtime::Runtime,
    url: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<WebSocketEditor>, &'a mut VisualTestContext) {
    init(runtime, cx);
    let request = WebSocketRequest {
        id: ItemId::new(),
        name: String::from("Edge"),
        url: url.to_string(),
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

fn socketio_tab<'a>(
    runtime: &tokio::runtime::Runtime,
    url: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<SocketIoEditor>, &'a mut VisualTestContext) {
    init(runtime, cx);
    let mut request = fresh_socketio_request();
    request.url = url.to_string();
    let (editor, cx) = cx.add_window_view(|window, cx| SocketIoEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

fn development() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: String::from("host"),
            value: Some(String::from("127.0.0.1:9")),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: Default::default(),
        }],
    );
    scopes
}

fn console_entries(cx: &mut VisualTestContext) -> Vec<console::ConsoleEntry> {
    cx.read(|cx| {
        cx.global::<ConsoleStore>()
            .entries()
            .iter()
            .cloned()
            .collect()
    })
}

#[gpui::test]
async fn test_refused_upgrade_says_refused_with_its_status_and_keeps_the_inline_error_short(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let url = refusing_server(&runtime);
    let (editor, cx) = websocket_tab(&runtime, &url, cx);

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Closed { .. })
    })
    .await;
    cx.run_until_parked();

    let (state, inline, events) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.state().text(),
            editor.inline_error().cloned(),
            editor.store().read(cx).events().to_vec(),
        )
    });
    assert_eq!(state, "Upgrade refused (HTTP 200)");
    let inline = inline.expect("the refusal shows inline");
    assert!(
        inline.message.chars().count() <= 201,
        "the inline error is a short preview, not the whole page ({} chars)",
        inline.message.chars().count()
    );
    assert!(
        !inline.message.contains('\n'),
        "the preview is one line of text"
    );
    assert!(inline.message.contains("HTTP 200"));
    assert!(
        !inline.fix.is_empty(),
        "the preview says where the full message is"
    );
    let full = events
        .iter()
        .find_map(|event| match event {
            SessionEvent::Error(error) => Some(error.message.clone()),
            _ => None,
        })
        .expect("the log keeps the full error row");
    assert!(
        full.contains("documentation examples"),
        "the log's Error row keeps the body"
    );
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Refused { status: 200 }
        })
    ));

    let entries = console_entries(cx);
    let entry = entries.last().expect("the attempt's Console entry");
    assert_eq!(entry.protocol, "websocket");
    assert_eq!(
        entry.status,
        Some(200),
        "the Console shows the refusal's status"
    );
    assert_eq!(entry.level, console::ConsoleLevel::Error);
}

#[gpui::test]
async fn test_invalid_url_attempt_is_labelled_websocket_and_logged_as_an_error_row(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let url = refusing_server(&runtime);
    let (editor, cx) = websocket_tab(&runtime, &url, cx);

    // A first attempt fills the log; the second, failing one must not leave its rows.
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Closed { .. })
    })
    .await;
    cx.run_until_parked();

    cx.update(|_window, cx| {
        let url_bar = editor.read(cx).url_bar().clone();
        url_bar.update(cx, |bar, cx| bar.set_url("not a url", cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Failed)
    })
    .await;
    cx.run_until_parked();

    let events = cx.read(|cx| editor.read(cx).store().read(cx).events().to_vec());
    assert_eq!(events.len(), 1, "the log holds only this attempt");
    assert!(
        matches!(events.first(), Some(SessionEvent::Error(_))),
        "the failed attempt has its Error row"
    );

    let entries = console_entries(cx);
    let entry = entries.last().expect("the failed attempt's Console entry");
    assert_eq!(entry.protocol, "websocket");
    assert_eq!(
        entry.method, None,
        "a WebSocket attempt is never labelled GET"
    );
}

#[gpui::test]
async fn test_unset_variable_names_the_variable_and_the_environment(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (editor, cx) = websocket_tab(&runtime, "{{nope}}/ws", cx);
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_scopes(development(), cx);
            editor.set_environment_name(Some(String::from("Development")), cx);
            editor.connect(window, cx);
        })
    });
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Failed)
    })
    .await;

    let message = cx.read(|cx| {
        editor
            .read(cx)
            .inline_error()
            .map(|error| error.message.clone())
    });
    assert_eq!(
        message.as_deref(),
        Some("{{nope}} is not set in Development.")
    );
}

#[gpui::test]
async fn test_socketio_failed_attempt_is_labelled_socketio_and_names_the_unset_variable(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let (editor, cx) = socketio_tab(&runtime, "{{nope}}/ws", cx);
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_scopes(development(), cx);
            editor.set_environment_name(Some(String::from("Development")), cx);
            editor.connect(window, cx);
        })
    });
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Failed)
    })
    .await;
    cx.run_until_parked();

    let (message, events) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.inline_error().map(|error| error.message.clone()),
            editor.store().read(cx).events().to_vec(),
        )
    });
    assert_eq!(
        message.as_deref(),
        Some("{{nope}} is not set in Development.")
    );
    assert!(matches!(events.as_slice(), [SessionEvent::Error(_)]));
    let entries = console_entries(cx);
    let entry = entries.last().expect("the failed attempt's Console entry");
    assert_eq!(entry.protocol, "socketio");
    assert_eq!(entry.method, None);
}
