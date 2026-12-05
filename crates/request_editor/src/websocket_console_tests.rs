//! A live WebSocket session shows in the Console as soon as it connects — the
//! handshake entry, then its message counts — not only once it has ended.

use std::collections::BTreeMap;

use api_model::{Auth, ItemId, SessionEvent, WebSocketRequest};
use console::ConsoleStore;
use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use websocket_client::test_echo_server::TestEchoServer;

use super::{ConnectionState, WebSocketEditor};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    url: String,
    cx: &'a mut TestAppContext,
) -> (Entity<WebSocketEditor>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let request = WebSocketRequest {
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
    };
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

#[gpui::test]
async fn test_live_websocket_session_shows_its_handshake_and_messages_in_the_console(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Connected { .. })
    })
    .await;
    cx.run_until_parked();
    let after_connect = cx.read(|cx| cx.global::<ConsoleStore>().entries().clone());
    assert_eq!(
        after_connect.len(),
        1,
        "the open session already has its Console entry"
    );
    let entry = after_connect.front().expect("the session entry");
    assert_eq!(entry.protocol, "websocket");
    assert_eq!(entry.status, Some(101), "the entry carries the handshake");

    cx.update(|_window, cx| {
        let composer = editor.read(cx).composer_input().clone();
        composer.update(cx, |area, cx| area.set_text("hello", cx));
        editor.update(cx, |editor, cx| editor.send_message(cx));
    });
    cx.condition(&editor, |editor, cx| {
        editor.store().read(cx).events().iter().any(|event| {
            matches!(event, SessionEvent::Received(message) if message.payload.bytes() == b"hello")
        })
    })
    .await;
    cx.run_until_parked();

    let entries = cx.read(|cx| cx.global::<ConsoleStore>().entries().clone());
    assert_eq!(
        entries.len(),
        1,
        "the session keeps one entry, updated in place"
    );
    let entry = entries.front().expect("the session entry");
    let text = format!("{}{}", entry.raw_request, entry.raw_response);
    assert!(
        text.contains("Sent: 1 message, 5 bytes") && text.contains("Received: 1 message, 5 bytes"),
        "the entry counts the sent and echoed message while live"
    );
}
