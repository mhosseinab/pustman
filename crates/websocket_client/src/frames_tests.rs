use std::collections::BTreeMap;

use api_model::{
    Auth, ItemId, Payload, ProtocolFields, SessionMessageKind, WebSocketOpcode, WebSocketRequest,
};
use futures::SinkExt;
use http_engine::SendSettings;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::{CloseInitiator, ComposeError, Composer, FrameEvent, FrameSession, compose};
use crate::connect::{ConnectNetwork, connect};
use crate::test_echo_server::TestEchoServer;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn open(runtime: &tokio::runtime::Runtime, url: String) -> FrameSession {
    let request = WebSocketRequest {
        id: ItemId::new(),
        name: "frames".to_string(),
        url,
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    };
    let network = ConnectNetwork {
        settings: SendSettings::default(),
        secret_store: None,
        runtime: runtime.handle().clone(),
    };
    let (handle, stream) = connect(&request, &[], network).expect("connect");
    let mut session = FrameSession::new(handle, stream);
    let connected = runtime.block_on(async {
        session.next().await;
        session.next().await
    });
    assert!(matches!(connected, Some(FrameEvent::Connected { .. })));
    session
}

/// A server that sends `frames` right after the upgrade, then waits for the client to go.
fn scripted_server(runtime: &tokio::runtime::Runtime, frames: Vec<tungstenite::Message>) -> String {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("bind");
    let address = listener.local_addr().expect("address");
    runtime.spawn(async move {
        if let Ok((stream, _)) = listener.accept().await
            && let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await
        {
            for frame in frames {
                if socket.send(frame).await.is_err() {
                    return;
                }
            }
            while let Some(Ok(_)) = futures::StreamExt::next(&mut socket).await {}
        }
    });
    format!("ws://{address}/")
}

fn opcode(message: &api_model::Message) -> WebSocketOpcode {
    let ProtocolFields::WebSocket { opcode } = message.fields else {
        panic!("not a WebSocket message");
    };
    opcode
}

#[test]
fn text_json_binary_echoed() {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("server");
    let mut session = open(&runtime, server.url("/"));

    let text = compose(&Composer::Text("hello".to_string())).expect("text");
    let json = compose(&Composer::Json(r#"{"a": [1, 2]}"#.to_string())).expect("json");
    let base64 = compose(&Composer::Base64("AAEC /w==".to_string())).expect("base64");
    let hex = compose(&Composer::Hex("de ad BE ef".to_string())).expect("hex");
    assert_eq!(json.kind, SessionMessageKind::Json);
    assert_eq!(base64.payload.bytes(), &[0, 1, 2, 255]);
    assert_eq!(hex.payload.bytes(), &[0xde, 0xad, 0xbe, 0xef]);

    let dir = std::env::temp_dir().join(format!("pustman-frames-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("payload.bin");
    std::fs::write(&path, [7u8, 8, 9]).expect("write");
    let file = runtime
        .block_on(super::compose_file(path, runtime.handle()))
        .expect("file");
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(file.payload.bytes(), &[7, 8, 9]);

    let sent = [text, json, base64, hex, file];
    for message in &sent {
        session.send(message.clone());
    }
    let mut echoed = Vec::new();
    runtime.block_on(async {
        while echoed.len() < sent.len() {
            match session.next().await {
                Some(FrameEvent::Received { message, control }) => {
                    assert!(!control);
                    echoed.push(message);
                }
                Some(FrameEvent::Sent(_)) => {}
                other => panic!("unexpected event {other:?}"),
            }
        }
    });
    for (sent, echoed) in sent.iter().zip(&echoed) {
        assert_eq!(sent.payload.bytes(), echoed.payload.bytes());
        let expected = if sent.kind == SessionMessageKind::Binary {
            WebSocketOpcode::Binary
        } else {
            WebSocketOpcode::Text
        };
        assert_eq!(opcode(echoed), expected);
    }
}

#[test]
fn invalid_json_rejected_before_send() {
    let error = compose(&Composer::Json("{\n  \"a\": 1,\n  oops\n}".to_string()))
        .expect_err("invalid JSON");
    assert_eq!(error, ComposeError::InvalidJson { line: 3, column: 3 });
    assert!(error.to_string().contains("line 3, column 3"));
    assert_eq!(
        compose(&Composer::Base64("not base64!".to_string())).err(),
        Some(ComposeError::InvalidBase64)
    );
    assert_eq!(
        compose(&Composer::Hex("abc".to_string())).err(),
        Some(ComposeError::InvalidHex)
    );
}

#[test]
fn close_code_and_reason_reported() {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("server");
    let mut session = open(&runtime, server.url("/"));
    assert_eq!(
        session.close(1005, "reserved"),
        Err(ComposeError::InvalidCloseCode { code: 1005 })
    );
    session.close(4000, "done").expect("close");
    let closed = runtime.block_on(session.next());
    let Some(FrameEvent::Closed {
        initiator,
        code,
        reason,
    }) = closed
    else {
        panic!("expected Closed, got {closed:?}");
    };
    assert_eq!(
        (initiator, code, reason.as_str()),
        (CloseInitiator::Client, Some(4000), "done")
    );

    let url = scripted_server(
        &runtime,
        vec![tungstenite::Message::Close(Some(CloseFrame {
            code: CloseCode::from(4001),
            reason: "bye".into(),
        }))],
    );
    let mut session = open(&runtime, url);
    let closed = runtime.block_on(session.next());
    let Some(FrameEvent::Closed {
        initiator,
        code,
        reason,
    }) = closed
    else {
        panic!("expected Closed, got {closed:?}");
    };
    assert_eq!(
        (initiator, code, reason.as_str()),
        (CloseInitiator::Server, Some(4001), "bye")
    );
}

#[test]
fn ping_pong_events_emitted() {
    let runtime = runtime();
    let url = scripted_server(
        &runtime,
        vec![
            tungstenite::Message::Ping(b"hi".to_vec().into()),
            tungstenite::Message::Pong(b"yo".to_vec().into()),
        ],
    );
    let mut session = open(&runtime, url);
    let (ping, pong) = runtime.block_on(async { (session.next().await, session.next().await) });
    for (event, expected, bytes) in [
        (ping, WebSocketOpcode::Ping, b"hi"),
        (pong, WebSocketOpcode::Pong, b"yo"),
    ] {
        let Some(FrameEvent::Received { message, control }) = event else {
            panic!("expected Received, got {event:?}");
        };
        assert!(control);
        assert_eq!(opcode(&message), expected);
        assert!(matches!(&message.payload, Payload::Inline(inline) if inline == bytes));
    }
}
