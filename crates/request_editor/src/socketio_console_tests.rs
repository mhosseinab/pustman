//! A live Socket.IO session shows in the Console as soon as it connects, and its
//! one entry counts what was emitted and received while the session is still open.

use std::collections::BTreeMap;

use api_model::{ItemId, SessionEvent, SocketIoRequest};
use console::ConsoleStore;
use futures::{SinkExt as _, StreamExt as _};
use gpui::{App, Entity, TestAppContext, VisualTestContext};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite;
use ui::test_support::{draw_window, init_test};

use super::SocketIoEditor;
use crate::websocket_editor::{ComposerKind, ConnectionState};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

/// A one-connection Socket.IO v4 server that accepts the namespace and echoes every
/// event it is sent back as a `pong` event.
fn echo_server(runtime: &tokio::runtime::Runtime) -> String {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    runtime.spawn(async move {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else {
            return;
        };
        let open = "0{\"sid\":\"engine\",\"upgrades\":[],\"pingInterval\":25000,\
                    \"pingTimeout\":20000,\"maxPayload\":1000000}";
        if socket
            .send(tungstenite::Message::Text(open.into()))
            .await
            .is_err()
        {
            return;
        }
        while let Some(Ok(frame)) = socket.next().await {
            let Ok(text) = frame.to_text() else { continue };
            let reply = if text.starts_with("40") {
                "40{\"sid\":\"namespace-socket\"}"
            } else if text.starts_with("42") {
                "42[\"pong\",\"p\"]"
            } else {
                continue;
            };
            if socket
                .send(tungstenite::Message::Text(reply.into()))
                .await
                .is_err()
            {
                return;
            }
        }
    });
    format!("http://{address}")
}

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    url: String,
    cx: &'a mut TestAppContext,
) -> (Entity<SocketIoEditor>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let request = SocketIoRequest {
        id: ItemId::new(),
        name: String::from("Chat"),
        url,
        path: String::from("/socket.io"),
        namespace: String::from("/"),
        headers: Vec::new(),
        auth_payload: String::new(),
        handshake_timeout_ms: None,
        listen: Vec::new(),
        all_events: true,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| SocketIoEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

/// Wait for `done`, letting tokio's threads deliver frames in real time.
async fn wait_until(
    editor: &Entity<SocketIoEditor>,
    cx: &mut VisualTestContext,
    done: impl Fn(&SocketIoEditor, &App) -> bool,
) {
    let executor = cx.executor();
    for _ in 0..200 {
        executor.run_until_parked();
        if cx.read(|cx| done(editor.read(cx), cx)) {
            return;
        }
        if let Some(error) = cx.read(|cx| editor.read(cx).inline_error.clone()) {
            panic!("the session failed: {}", error.message);
        }
        executor.timer(std::time::Duration::from_millis(50)).await;
    }
    panic!("the condition did not hold within 10 seconds");
}

#[gpui::test]
async fn test_live_socketio_session_shows_its_entry_and_messages_in_the_console(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let (editor, cx) = open_editor(&runtime, echo_server(&runtime), cx);

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    wait_until(&editor, cx, |editor, _| {
        matches!(editor.state(), ConnectionState::Connected { .. })
    })
    .await;
    let after_connect = cx.read(|cx| cx.global::<ConsoleStore>().entries().clone());
    assert_eq!(
        after_connect.len(),
        1,
        "the open session already has its Console entry"
    );
    assert_eq!(
        after_connect.front().expect("the session entry").protocol,
        "socketio"
    );

    cx.update(|_window, cx| {
        let (event_input, argument_input) = {
            let editor = editor.read(cx);
            (
                editor.event_input().clone(),
                editor.arguments().first().map(|each| each.input().clone()),
            )
        };
        event_input.update(cx, |input, cx| input.set_text("ping", cx));
        if let Some(input) = argument_input {
            input.update(cx, |input, cx| input.set_text("1", cx));
        }
        editor.update(cx, |editor, cx| {
            editor.set_argument_kind(0, ComposerKind::Json, cx);
            editor.emit(cx);
        });
    });
    wait_until(&editor, cx, |editor, cx| {
        editor
            .store()
            .read(cx)
            .events()
            .iter()
            .any(|event| matches!(event, SessionEvent::Received(_)))
    })
    .await;

    let entries = cx.read(|cx| cx.global::<ConsoleStore>().entries().clone());
    assert_eq!(
        entries.len(),
        1,
        "the session keeps one entry, updated in place"
    );
    let entry = entries.front().expect("the session entry");
    assert!(
        entry.raw_response.contains("Sent: 1 message")
            && entry.raw_response.contains("Received: 1 message"),
        "the entry counts the emit and the reply while live"
    );
}
