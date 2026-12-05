//! The WebSocket editor (REQ-WS-01..05): Connect opens a session whose sent and echoed
//! messages land in the Message log, Disconnect closes it with the code and reason,
//! closing the tab closes the socket, and ping/pong stay out of the log until the
//! toggle is on.
//!
//! The sessions cross a real loopback socket (`websocket_client`'s test echo server, or
//! a scripted tokio-tungstenite server), on a tokio runtime handed to `gpui_tokio`.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Auth, ItemId, ProtocolFields, SessionEvent, WebSocketOpcode, WebSocketRequest};
use futures::{SinkExt as _, StreamExt as _};
use gpui::{App, Entity, TestAppContext, VisualTestContext};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite;
use ui::test_support::{draw_window, init_test};
use websocket_client::frames::CloseInitiator;
use websocket_client::test_echo_server::TestEchoServer;
use workspace::Item as _;

use super::{ConnectionState, WEBSOCKET_STATUS_SELECTOR, WebSocketEditor};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

fn request(url: String) -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        url,
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    url: String,
    cx: &'a mut TestAppContext,
) -> (Entity<WebSocketEditor>, &'a mut VisualTestContext) {
    // Frames arrive from tokio's threads: the scheduler may park for them.
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|window, cx| WebSocketEditor::new(request(url), window, cx));
    draw_window(cx);
    (editor, cx)
}

async fn connect(editor: &Entity<WebSocketEditor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    cx.condition(editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Connected { .. })
    })
    .await;
}

fn send(editor: &Entity<WebSocketEditor>, text: &str, cx: &mut VisualTestContext) {
    cx.update(|_window, cx| {
        let composer = editor.read(cx).composer_input().clone();
        composer.update(cx, |area, cx| area.set_text(text, cx));
        editor.update(cx, |editor, cx| editor.send_message(cx));
    });
}

/// The received messages in the log, as (opcode, payload text).
fn received(editor: &Entity<WebSocketEditor>, cx: &App) -> Vec<(WebSocketOpcode, String)> {
    editor
        .read(cx)
        .store()
        .read(cx)
        .events()
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Received(message) => match message.fields {
                ProtocolFields::WebSocket { opcode } => Some((
                    opcode,
                    String::from_utf8_lossy(message.payload.bytes()).into_owned(),
                )),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[gpui::test]
async fn connect_send_and_receive_in_log(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);

    connect(&editor, cx).await;
    send(&editor, "hello", cx);
    cx.condition(&editor, |editor, cx| {
        editor.store().read(cx).events().iter().any(|event| {
            matches!(event, SessionEvent::Received(message) if message.payload.bytes() == b"hello")
        })
    })
    .await;
    draw_window(cx);

    let (sent, previews, title) = cx.read(|cx| {
        let store = editor.read(cx).store().read(cx);
        let sent = store
            .events()
            .iter()
            .any(|event| matches!(event, SessionEvent::Sent(message) if message.payload.bytes() == b"hello"));
        let log = editor.read(cx).log().read(cx);
        let previews: Vec<String> = (0..store.end_seq())
            .filter_map(|seq| log.summary(seq, cx))
            .map(|row| row.preview.to_string())
            .collect();
        (sent, previews, editor.read(cx).tab_title(cx))
    });
    assert!(sent, "the sent message is a row of the log");
    assert!(
        previews
            .iter()
            .filter(|preview| *preview == "hello")
            .count()
            >= 2,
        "the log lists the sent and the echoed message, got {previews:?}"
    );
    assert!(
        !title.contains("connected"),
        "the state lives on the status chip, not the tab title: {title}"
    );
    assert!(
        cx.debug_bounds(Box::leak(
            format!("{WEBSOCKET_STATUS_SELECTOR}-Connected").into_boxed_str()
        ))
        .is_some(),
        "the status line reads Connected"
    );
}

#[gpui::test]
async fn disconnect_with_code_and_reason(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);
    connect(&editor, cx).await;

    cx.update(|_window, cx| {
        let (code, reason) = {
            let editor = editor.read(cx);
            (
                editor.close_code_input().clone(),
                editor.close_reason_input().clone(),
            )
        };
        code.update(cx, |input, cx| input.set_text("4000", cx));
        reason.update(cx, |input, cx| input.set_text("done here", cx));
        editor.update(cx, |editor, cx| editor.disconnect(cx));
    });
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Closed { .. })
    })
    .await;
    draw_window(cx);

    let (state, title) = cx.read(|cx| {
        (
            editor.read(cx).state().clone(),
            editor.read(cx).tab_title(cx),
        )
    });
    assert_eq!(
        state,
        ConnectionState::Closed {
            initiator: CloseInitiator::Client,
            code: Some(4000),
            reason: String::from("done here"),
        }
    );
    assert!(
        !title.contains("closed"),
        "the state lives on the status chip, not the tab title: {title}"
    );
    let status = format!("{WEBSOCKET_STATUS_SELECTOR}-Closed with code 4000: done here");
    assert!(
        cx.debug_bounds(Box::leak(status.into_boxed_str()))
            .is_some(),
        "the status line shows the code and reason"
    );
}

#[gpui::test]
async fn closing_tab_disconnects(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);
    connect(&editor, cx).await;
    assert_eq!(server.closed_connections(), 0);

    drop(editor);
    cx.update(|window, _cx| window.remove_window());
    cx.run_until_parked();

    let executor = cx.executor();
    for _ in 0..200 {
        if server.closed_connections() == 1 {
            break;
        }
        executor.timer(Duration::from_millis(50)).await;
        executor.run_until_parked();
    }
    assert_eq!(
        server.closed_connections(),
        1,
        "closing the tab closes its socket"
    );
}

/// A server that answers every text frame with a ping, then the frame itself.
fn pinging_server(runtime: &tokio::runtime::Runtime) -> String {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    runtime.spawn(async move {
        if let Ok((stream, _)) = listener.accept().await
            && let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await
        {
            while let Some(Ok(frame)) = socket.next().await {
                if frame.is_text() {
                    let ping = tungstenite::Message::Ping(b"are you there".to_vec().into());
                    if socket.send(ping).await.is_err() || socket.send(frame).await.is_err() {
                        return;
                    }
                }
            }
        }
    });
    format!("ws://{address}/")
}

#[gpui::test]
async fn ping_pong_hidden_until_toggled(cx: &mut TestAppContext) {
    let runtime = runtime();
    let url = pinging_server(&runtime);
    let (editor, cx) = open_editor(&runtime, url, cx);
    connect(&editor, cx).await;

    send(&editor, "one", cx);
    cx.condition(&editor, |editor, cx| {
        editor.hidden_control_frames() == 1
            && editor.store().read(cx).events().iter().any(|event| {
                matches!(event, SessionEvent::Received(message) if message.payload.bytes() == b"one")
            })
    })
    .await;
    let before = cx.read(|cx| received(&editor, cx));
    assert_eq!(
        before,
        vec![(WebSocketOpcode::Text, String::from("one"))],
        "the ping is not in the log while the toggle is off"
    );

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| editor.set_show_control_frames(true, cx))
    });
    send(&editor, "two", cx);
    cx.condition(&editor, |editor, cx| {
        editor.store().read(cx).events().iter().any(|event| {
            matches!(event, SessionEvent::Received(message) if message.payload.bytes() == b"two")
        })
    })
    .await;
    let after = cx.read(|cx| received(&editor, cx));
    assert_eq!(
        after,
        vec![
            (WebSocketOpcode::Text, String::from("one")),
            (WebSocketOpcode::Ping, String::from("are you there")),
            (WebSocketOpcode::Text, String::from("two")),
        ],
        "with the toggle on, the ping is a row of the log"
    );
    assert_eq!(cx.read(|cx| editor.read(cx).hidden_control_frames()), 1);
}
