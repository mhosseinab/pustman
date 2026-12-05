//! WebSocket and Socket.IO acceptance criteria (PRD §11, §5.4/§5.5): a WebSocket session against an echo
//! server, a Socket.IO session against a server that acknowledges and emits, and a
//! 100,000-event log that stays bounded in memory and in rendered rows.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helper fns below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{
    Auth, CloseReason, ItemId, Message, Payload, ProtocolFields, SecretValues, SessionEvent,
    SessionMessageKind, SocketIoRequest, WebSocketOpcode, WebSocketRequest,
};
use futures::StreamExt;
use gpui::{AppContext as _, Focusable as _, TestAppContext};
use http_engine::SendSettings;
use hyper_util::rt::TokioIo;
use pustman_actions::message_log::{Clear, ConfirmClear};
use response_viewer::session_log::SessionLog;
use response_viewer::session_store::{SPILL_THRESHOLD, SessionStore};
use serde_json::Value;
use socketioxide::SocketIo;
use socketioxide::extract::{AckSender, Data, SocketRef};
use tokio::net::TcpListener;
use ui::test_support::{draw_window, init_test};
use websocket_client::connect::{ConnectNetwork, connect};
use websocket_client::frames::{Composer, compose};
use websocket_client::socketio::connect_socketio;
use websocket_client::socketio_emit::SocketIoEmitter;
use websocket_client::test_echo_server::TestEchoServer;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn network(runtime: &tokio::runtime::Runtime) -> ConnectNetwork {
    ConnectNetwork {
        settings: SendSettings::default(),
        secret_store: None,
        runtime: runtime.handle().clone(),
    }
}

fn inline(message: &Message) -> Vec<u8> {
    match &message.payload {
        Payload::Inline(bytes) => bytes.clone(),
        Payload::Spilled { .. } => panic!("the payload must be inline"),
    }
}

#[test]
fn websocket_echo_ac() {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("server");
    let request = WebSocketRequest {
        id: ItemId::new(),
        name: "echo".to_string(),
        url: server.url("/"),
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: vec!["chat.v1".to_string(), "chat.v2".to_string()],
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    };
    let (handle, mut stream) = connect(&request, &[], network(&runtime)).expect("connect");

    let sent = [
        Composer::Text("hello".to_string()),
        Composer::Json(r#"{"n": 1}"#.to_string()),
        Composer::Hex("00ff10".to_string()),
    ];
    for composer in &sent {
        handle.send(compose(composer).expect("composes"));
    }
    // Close only after the third echo, or the close would race the echoes.
    let mut events = Vec::new();
    let mut received = 0;
    runtime.block_on(async {
        while let Some(event) = stream.next().await {
            if matches!(event, SessionEvent::Received(_)) {
                received += 1;
            }
            events.push(event);
            if received == 3 {
                break;
            }
        }
    });
    handle.close(4000, "bye");
    runtime.block_on(async {
        while let Some(event) = stream.next().await {
            let closed = matches!(event, SessionEvent::Closed { .. });
            events.push(event);
            if closed {
                break;
            }
        }
    });

    let mut log = SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for event in events {
            log.push(event).await.expect("push");
        }
    });
    let rows = log.events();
    assert!(matches!(
        rows.first(),
        Some(SessionEvent::Connecting { .. })
    ));
    let Some(SessionEvent::Connected { details }) = rows.get(1) else {
        panic!("the second row must be Connected");
    };
    assert_eq!(details.response_status, Some(101));
    assert_eq!(details.protocol.as_deref(), Some("chat.v1"));

    let messages = |want_received: bool| -> Vec<(SessionMessageKind, Vec<u8>)> {
        rows.iter()
            .filter_map(|event| match event {
                SessionEvent::Sent(message) if !want_received => Some(message),
                SessionEvent::Received(message) if want_received => Some(message),
                _ => None,
            })
            .map(|message| (message.kind, inline(message)))
            .collect()
    };
    let expected = |json_kind| {
        vec![
            (SessionMessageKind::Text, b"hello".to_vec()),
            (json_kind, br#"{"n": 1}"#.to_vec()),
            (SessionMessageKind::Binary, vec![0x00, 0xff, 0x10]),
        ]
    };
    assert_eq!(messages(false), expected(SessionMessageKind::Json));
    // The wire has no JSON frame type: the echo of the JSON message is a text frame.
    assert_eq!(messages(true), expected(SessionMessageKind::Text));
    assert!(rows.iter().all(|event| match event {
        SessionEvent::Received(message) => matches!(
            message.fields,
            ProtocolFields::WebSocket {
                opcode: WebSocketOpcode::Text | WebSocketOpcode::Binary
            }
        ),
        _ => true,
    }));
    assert!(matches!(
        rows.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Client
        })
    ));
}

/// A server on `/`: `ack` is acknowledged with its data and followed by a `news` event.
fn start_socketio_server(runtime: &tokio::runtime::Runtime) -> String {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("bind");
    let address = listener.local_addr().expect("address");
    let _guard = runtime.enter();
    let (service, io) = SocketIo::new_svc();
    io.ns("/", async |socket: SocketRef| {
        socket.on(
            "ack",
            async |socket: SocketRef, Data(data): Data<Value>, ack: AckSender| {
                ack.send(&data).expect("ack");
                socket.emit("news", &"fresh").expect("emit");
            },
        );
    });
    runtime.spawn(async move {
        while let Ok((stream, _peer)) = listener.accept().await {
            let service = service.clone();
            tokio::spawn(async move {
                let connection = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .with_upgrades();
                connection.await.ok();
            });
        }
    });
    format!("http://{address}")
}

type SocketIoRow = (bool, String, Option<u64>, String);

fn socketio_row(event: &SessionEvent) -> Option<SocketIoRow> {
    let (received, message) = match event {
        SessionEvent::Sent(message) => (false, message),
        SessionEvent::Received(message) => (true, message),
        _ => return None,
    };
    let ProtocolFields::SocketIo { event, ack_id } = &message.fields else {
        return None;
    };
    Some((
        received,
        event.clone(),
        *ack_id,
        String::from_utf8_lossy(&inline(message)).into_owned(),
    ))
}

#[test]
fn socketio_ac() {
    let runtime = runtime();
    let url = start_socketio_server(&runtime);
    let request = SocketIoRequest {
        id: ItemId::new(),
        name: "socket".to_string(),
        url,
        path: "/socket.io".to_string(),
        namespace: "/".to_string(),
        headers: Vec::new(),
        auth_payload: String::new(),
        handshake_timeout_ms: Some(5_000),
        listen: Vec::new(),
        all_events: true,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    };
    let (handle, mut stream) = connect_socketio(&request, network(&runtime)).expect("connect");
    runtime.block_on(async {
        while let Some(event) = stream.next().await {
            if matches!(event, SessionEvent::Connected { .. }) {
                return;
            }
        }
        panic!("the session ended before connecting");
    });

    let emitter = SocketIoEmitter::new(handle);
    let ack_id = emitter
        .emit("ack", &[Composer::Json(r#"{"n": 1}"#.to_string())], true)
        .expect("emit")
        .expect("an ack id");
    let rows: Vec<SocketIoRow> = runtime.block_on(async {
        let mut rows = Vec::new();
        while let Some(event) = stream.next().await {
            if let Some(row) = socketio_row(&event) {
                rows.push(row);
            }
            let reply = rows.iter().any(|row| row.0 && row.2.is_some());
            let news = rows.iter().any(|row| row.0 && row.1 == "news");
            if reply && news {
                break;
            }
        }
        rows
    });

    assert_eq!(
        rows.first(),
        Some(&(
            false,
            "ack".to_string(),
            Some(ack_id),
            r#"["ack",{"n":1}]"#.to_string()
        ))
    );
    assert!(
        rows.contains(&(
            true,
            String::new(),
            Some(ack_id),
            r#"[{"n":1}]"#.to_string()
        )),
        "the reply must carry the emit's ack id, got {rows:?}"
    );
    assert!(
        rows.contains(&(
            true,
            "news".to_string(),
            None,
            r#"["news","fresh"]"#.to_string()
        )),
        "the named event must be received, got {rows:?}"
    );
}

fn spilled_paths(store: &SessionStore) -> Vec<PathBuf> {
    store
        .events()
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Received(Message {
                payload: Payload::Spilled { path, .. },
                ..
            }) => Some(path.clone()),
            _ => None,
        })
        .collect()
}

fn received(payload: Vec<u8>) -> SessionEvent {
    SessionEvent::Received(Message {
        at: 1,
        kind: SessionMessageKind::Text,
        size: payload.len() as u64,
        payload: Payload::Inline(payload),
        fields: ProtocolFields::None,
    })
}

#[gpui::test]
async fn hundred_thousand_event_log_ac(cx: &mut TestAppContext) {
    // 100,000 events of 200 bytes hold 20 MB; three 1.5 MB payloads would add 4.5 MB
    // more if they stayed in memory. Spilled, each keeps only its preview.
    const TOTAL: usize = 100_000;
    const INLINE_CAP: usize = 24 * 1024 * 1024;
    const BIG: usize = SPILL_THRESHOLD + SPILL_THRESHOLD / 2;
    let runtime = runtime();
    let mut store = SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for index in 0..TOTAL - 1 {
            let payload = if index % 33_333 == 0 {
                vec![b'a'; BIG]
            } else {
                vec![b'x'; 200]
            };
            store.push(received(payload)).await.expect("push");
        }
    });
    assert_eq!(spilled_paths(&store).len(), 3);

    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|_, cx| {
        let store = cx.new(|_| store);
        SessionLog::new(store, cx)
    });
    let store = cx.read(|cx| log.read(cx).store().clone());
    // The 100,000th event arrives while the log is open, so the log follows it to the end.
    let secrets = cx.read(|cx| store.read(cx).secrets());
    let last = runtime
        .block_on(SessionStore::prepare(received(vec![b'x'; 200]), &secrets))
        .expect("prepare");
    store.update(cx, |store, cx| {
        store.push_prepared(last);
        cx.notify();
    });
    cx.run_until_parked();
    draw_window(cx);
    draw_window(cx);

    let drawn = (0..TOTAL)
        .filter(|&seq| {
            let id = cx.read(|cx| log.read(cx).row_element_id(seq));
            let selector: &'static str = Box::leak(id.to_string().into_boxed_str());
            cx.debug_bounds(selector).is_some()
        })
        .collect::<Vec<_>>();
    assert_eq!(cx.read(|cx| store.read(cx).len()), TOTAL);
    assert!(
        !drawn.is_empty() && drawn.len() < 200,
        "only the visible rows render, got {}",
        drawn.len()
    );
    assert!(
        drawn.contains(&(TOTAL - 1)),
        "the log follows the newest row"
    );
    assert!(!drawn.contains(&0));

    let (inline_bytes, paths) = cx.read(|cx| {
        let store = store.read(cx);
        (store.inline_bytes(), spilled_paths(store))
    });
    assert!(
        inline_bytes < INLINE_CAP,
        "inline bytes {inline_bytes} must stay under the {INLINE_CAP} byte cap"
    );
    assert_eq!(paths.len(), 3);
    assert!(paths.iter().all(|path| path.exists()));

    cx.update(|window, cx| window.focus(&log.focus_handle(cx), cx));
    cx.dispatch_action(Clear);
    cx.run_until_parked();
    cx.dispatch_action(ConfirmClear);
    cx.run_until_parked();
    assert!(cx.read(|cx| store.read(cx).is_empty()));
    assert!(
        paths.iter().all(|path| !path.exists()),
        "clearing must delete the spill files"
    );
}
