//! The Socket.IO editor (REQ-SIO-01..04): an emit with an ack shows the server's reply
//! linked by its ack id, listen-list edits filter the open session's log, and
//! `NewSocketIoRequest` opens the editor.
//!
//! The sessions cross a real loopback socket: a scripted Socket.IO v4 server on
//! tokio-tungstenite that acks `ack` with its arguments, and answers `trigger` by emitting
//! `news` and `weather` and then acking.

use std::collections::BTreeMap;

use api_model::{ItemId, ProtocolFields, SessionEvent, SocketIoRequest};
use futures::{SinkExt as _, StreamExt as _};
use gpui::{App, Entity, TestAppContext, VisualTestContext};
use pustman_actions::workspace::NewSocketIoRequest;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::SocketIoEditor;
use crate::websocket_editor::{ComposerKind, ConnectionState};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

/// The Socket.IO packets (without the Engine.IO `4`) answering one client packet.
fn replies(packet: &str) -> Vec<String> {
    if packet.starts_with('0') {
        return vec![String::from("0{\"sid\":\"namespace-socket\"}")];
    }
    let Some(rest) = packet.strip_prefix('2') else {
        return Vec::new();
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let ack_id = &rest[..digits];
    let Ok(serde_json::Value::Array(mut values)) = serde_json::from_str(&rest[digits..]) else {
        return Vec::new();
    };
    let event = values.remove(0);
    match event.as_str() {
        Some("ack") => vec![format!("3{ack_id}{}", serde_json::Value::Array(values))],
        Some("trigger") => vec![
            String::from("2[\"news\",\"n\"]"),
            String::from("2[\"weather\",\"w\"]"),
            format!("3{ack_id}[]"),
        ],
        _ => Vec::new(),
    }
}

/// A one-connection Socket.IO v4 server over the WebSocket transport.
fn scripted_server(runtime: &tokio::runtime::Runtime) -> String {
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
            let Some(packet) = text.strip_prefix('4') else {
                continue;
            };
            for reply in replies(packet) {
                let reply = format!("4{reply}");
                if socket
                    .send(tungstenite::Message::Text(reply.into()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
    });
    format!("http://{address}")
}

fn request(url: String, listen: &[&str], all_events: bool) -> SocketIoRequest {
    SocketIoRequest {
        id: ItemId::new(),
        name: String::from("Chat"),
        url,
        path: String::from("/socket.io"),
        namespace: String::from("/"),
        headers: Vec::new(),
        auth_payload: String::new(),
        handshake_timeout_ms: None,
        listen: listen.iter().map(|name| name.to_string()).collect(),
        all_events,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    request: SocketIoRequest,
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
    let (editor, cx) = cx.add_window_view(|window, cx| SocketIoEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

async fn connect(editor: &Entity<SocketIoEditor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    wait_until(editor, cx, |editor, _| {
        matches!(editor.state(), ConnectionState::Connected { .. })
    })
    .await;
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
        executor.timer(std::time::Duration::from_millis(50)).await;
    }
    panic!("the condition did not hold within 10 seconds");
}

fn emit(editor: &Entity<SocketIoEditor>, event: &str, argument: &str, cx: &mut VisualTestContext) {
    cx.update(|_window, cx| {
        let (event_input, argument_input) = {
            let editor = editor.read(cx);
            (
                editor.event_input().clone(),
                editor.arguments().first().map(|each| each.input().clone()),
            )
        };
        event_input.update(cx, |input, cx| input.set_text(event, cx));
        if let Some(input) = argument_input {
            input.update(cx, |input, cx| input.set_text(argument, cx));
        }
        editor.update(cx, |editor, cx| {
            editor.set_argument_kind(0, ComposerKind::Json, cx);
            editor.set_ack(true, cx);
            editor.emit(cx);
        });
    });
}

/// (sent?, event, ack id) of every event row in the log.
fn rows(editor: &Entity<SocketIoEditor>, cx: &App) -> Vec<(bool, String, Option<u64>)> {
    editor
        .read(cx)
        .store()
        .read(cx)
        .events()
        .iter()
        .filter_map(|event| {
            let (sent, message) = match event {
                SessionEvent::Sent(message) => (true, message),
                SessionEvent::Received(message) => (false, message),
                _ => return None,
            };
            match &message.fields {
                ProtocolFields::SocketIo { event, ack_id } => Some((sent, event.clone(), *ack_id)),
                _ => None,
            }
        })
        .collect()
}

fn has_ack_reply(editor: &SocketIoEditor, id: u64, cx: &App) -> bool {
    editor.store().read(cx).events().iter().any(|event| {
        matches!(event, SessionEvent::Received(message)
            if matches!(&message.fields, ProtocolFields::SocketIo { ack_id: Some(ack), .. } if *ack == id))
    })
}

#[gpui::test]
async fn emit_with_ack_shows_linked_reply(cx: &mut TestAppContext) {
    let runtime = runtime();
    let url = scripted_server(&runtime);
    let (editor, cx) = open_editor(&runtime, request(url, &[], true), cx);
    connect(&editor, cx).await;

    emit(&editor, "ack", "{\"hello\":\"world\"}", cx);
    wait_until(&editor, cx, |editor, cx| has_ack_reply(editor, 0, cx)).await;
    draw_window(cx);

    let (rows, reply) = cx.read(|cx| {
        let reply =
            editor
                .read(cx)
                .store()
                .read(cx)
                .events()
                .iter()
                .find_map(|event| match event {
                    SessionEvent::Received(message) => {
                        Some(String::from_utf8_lossy(message.payload.bytes()).into_owned())
                    }
                    _ => None,
                });
        (rows(&editor, cx), reply)
    });
    assert_eq!(
        rows,
        vec![
            (true, String::from("ack"), Some(0)),
            (false, String::new(), Some(0)),
        ],
        "the emit and its reply carry the same ack id"
    );
    assert!(
        reply.is_some_and(|reply| reply.contains("\"hello\":\"world\"")),
        "the reply carries the acknowledged data"
    );
}

#[gpui::test]
async fn listen_list_edits_filter_live(cx: &mut TestAppContext) {
    let runtime = runtime();
    let url = scripted_server(&runtime);
    let (editor, cx) = open_editor(&runtime, request(url, &["news"], false), cx);
    connect(&editor, cx).await;

    emit(&editor, "trigger", "1", cx);
    wait_until(&editor, cx, |editor, cx| has_ack_reply(editor, 0, cx)).await;
    let received_before: Vec<String> = cx.read(|cx| {
        rows(&editor, cx)
            .into_iter()
            .filter(|(sent, event, _)| !sent && !event.is_empty())
            .map(|(_, event, _)| event)
            .collect()
    });
    assert_eq!(received_before, vec![String::from("news")]);

    cx.update(|_window, cx| {
        let listen = editor.read(cx).listen_input().clone();
        listen.update(cx, |input, cx| input.set_text("news, weather", cx));
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().listen.clone()),
        vec![String::from("news"), String::from("weather")]
    );
    emit(&editor, "trigger", "2", cx);
    wait_until(&editor, cx, |editor, cx| has_ack_reply(editor, 1, cx)).await;
    let received_after: Vec<String> = cx.read(|cx| {
        rows(&editor, cx)
            .into_iter()
            .filter(|(sent, event, _)| !sent && !event.is_empty())
            .map(|(_, event, _)| event)
            .collect()
    });
    assert_eq!(
        received_after,
        vec![
            String::from("news"),
            String::from("news"),
            String::from("weather"),
        ],
        "the edited list applies to the open session's next events"
    );
    assert!(
        matches!(
            cx.read(|cx| editor.read(cx).state().clone()),
            ConnectionState::Connected { .. }
        ),
        "the edit did not reconnect"
    );
}

#[gpui::test]
fn new_socketio_request_opens_editor(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);

    cx.dispatch_action(NewSocketIoRequest);
    cx.run_until_parked();
    draw_window(cx);

    let (tab_count, draft) = cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            let pane = workspace.center_pane().read(cx);
            let draft = pane
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<SocketIoEditor>().ok())
                .map(|editor| editor.read(cx).draft().clone());
            (pane.item_ids().len(), draft)
        })
    });
    assert_eq!(tab_count, 1);
    let draft = draft.expect("the active tab is a Socket.IO editor");
    assert_eq!(draft.name, "Untitled Socket.IO Request");
    assert_eq!(draft.path, "/socket.io");
    assert_eq!(draft.namespace, "/");
    assert!(draft.all_events, "a new request logs every event");
}
