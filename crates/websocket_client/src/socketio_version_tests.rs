use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{ItemId, ProtocolFields, SessionEvent, SocketIoRequest};
use futures::StreamExt;
use http_engine::{SendSettings, TransportError};

use super::SocketIoVersion;
use crate::connect::ConnectNetwork;
use crate::frames::Composer;
use crate::socketio::{SocketIoHandle, SocketIoStream, connect_socketio_version};
use crate::socketio_emit::SocketIoEmitter;
use crate::socketio_test_server_legacy::{LegacyOptions, Received, TestLegacySocketIoServer};
use crate::test_socketio_server::{GOOD_TOKEN, TestSocketIoServer};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn request(url: String, namespace: &str, auth_payload: &str) -> SocketIoRequest {
    SocketIoRequest {
        id: ItemId::new(),
        name: "socket".to_string(),
        url,
        path: "/socket.io".to_string(),
        namespace: namespace.to_string(),
        headers: Vec::new(),
        auth_payload: auth_payload.to_string(),
        handshake_timeout_ms: Some(5_000),
        listen: Vec::new(),
        all_events: true,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn open(
    runtime: &tokio::runtime::Runtime,
    request: &SocketIoRequest,
    version: SocketIoVersion,
) -> Result<(SocketIoHandle, SocketIoStream), TransportError> {
    let network = ConnectNetwork {
        settings: SendSettings::default(),
        secret_store: None,
        runtime: runtime.handle().clone(),
    };
    connect_socketio_version(request, version, network)
}

/// Events until `stop` matches one (inclusive), bounded so a broken session fails fast.
fn collect_until(
    runtime: &tokio::runtime::Runtime,
    stream: &mut SocketIoStream,
    stop: impl Fn(&SessionEvent) -> bool,
) -> Vec<SessionEvent> {
    runtime.block_on(async {
        let mut events = Vec::new();
        let collect = async {
            while let Some(event) = stream.next().await {
                let last = stop(&event);
                events.push(event);
                if last {
                    break;
                }
            }
        };
        let _elapsed = tokio::time::timeout(Duration::from_secs(10), collect).await;
        events
    })
}

fn is_connected(event: &SessionEvent) -> bool {
    matches!(event, SessionEvent::Connected { .. })
}

fn is_closed(event: &SessionEvent) -> bool {
    matches!(event, SessionEvent::Closed { .. })
}

fn error_text(events: &[SessionEvent]) -> Option<String> {
    events.iter().find_map(|event| match event {
        SessionEvent::Error(error) => Some(error.message.clone()),
        _ => None,
    })
}

#[test]
fn v2_handshake_uses_eio3_and_auto_joins_default_namespace() {
    let runtime = runtime();
    let options = LegacyOptions {
        auto_join_root: true,
        ..LegacyOptions::default()
    };
    let server = TestLegacySocketIoServer::start(runtime.handle(), options).expect("server");
    let request = request(server.url(), "/", "");

    let (_handle, mut stream) = open(&runtime, &request, SocketIoVersion::V2).expect("connect");
    let events = collect_until(&runtime, &mut stream, is_connected);

    assert!(events.last().is_some_and(is_connected), "got {events:?}");
    let queries = server.queries();
    assert_eq!(queries.len(), 1);
    assert!(queries[0].contains("EIO=3"), "query {queries:?}");
    assert!(
        !server.texts().iter().any(|text| text.starts_with("40")),
        "V2 must not send CONNECT for /: {:?}",
        server.texts()
    );
}

#[test]
fn v3_connects_to_namespace_without_auth() {
    let runtime = runtime();
    let server = TestLegacySocketIoServer::start(runtime.handle(), LegacyOptions::default())
        .expect("server");
    let request = request(server.url(), "admin", "");

    let (handle, mut stream) = open(&runtime, &request, SocketIoVersion::V3).expect("connect");
    let events = collect_until(&runtime, &mut stream, is_connected);

    assert!(events.last().is_some_and(is_connected), "got {events:?}");
    assert_eq!(handle.namespace(), "/admin");
    assert!(server.queries()[0].contains("EIO=3"));
    assert_eq!(server.texts(), vec!["40/admin,".to_string()]);
}

#[test]
fn eio3_client_sends_ping_and_times_out_without_pong() {
    let runtime = runtime();
    let options = LegacyOptions {
        ping_interval_ms: 50,
        ping_timeout_ms: 100,
        answer_pings: false,
        auto_join_root: true,
    };
    let server = TestLegacySocketIoServer::start(runtime.handle(), options).expect("server");
    let request = request(server.url(), "/", "");

    let (_handle, mut stream) = open(&runtime, &request, SocketIoVersion::V2).expect("connect");
    let events = collect_until(&runtime, &mut stream, is_closed);

    assert!(server.texts().contains(&"2".to_string()), "no ping sent");
    let error = error_text(&events).expect("a ping timeout error");
    assert!(error.contains("did not answer a ping"), "error {error}");
    assert!(events.last().is_some_and(is_closed), "got {events:?}");
}

#[test]
fn v2_error_packet_surfaces_server_message() {
    let runtime = runtime();
    let options = LegacyOptions {
        auto_join_root: true,
        ..LegacyOptions::default()
    };
    let server = TestLegacySocketIoServer::start(runtime.handle(), options).expect("server");
    let request = request(server.url(), "/denied", "");

    let (_handle, mut stream) = open(&runtime, &request, SocketIoVersion::V2).expect("connect");
    let events = collect_until(&runtime, &mut stream, is_closed);

    let error = error_text(&events).expect("the server's error");
    assert!(error.starts_with("error:"), "error {error}");
    assert!(error.contains("Not authorized"), "error {error}");
    assert!(!events.iter().any(is_connected), "got {events:?}");
}

#[test]
fn v3_ack_round_trip() {
    let runtime = runtime();
    let server = TestLegacySocketIoServer::start(runtime.handle(), LegacyOptions::default())
        .expect("server");
    let request = request(server.url(), "/chat", "");
    let (handle, mut stream) = open(&runtime, &request, SocketIoVersion::V3).expect("connect");
    collect_until(&runtime, &mut stream, is_connected);

    let emitter = SocketIoEmitter::new(handle);
    let ack_id = emitter
        .emit("hello", &[Composer::Json("{\"n\":1}".to_string())], true)
        .expect("emit");
    let events = collect_until(&runtime, &mut stream, |event| {
        matches!(event, SessionEvent::Received(_))
    });

    assert_eq!(ack_id, Some(0));
    assert!(
        server
            .texts()
            .contains(&r#"42/chat,0["hello",{"n":1}]"#.to_string())
    );
    let Some(SessionEvent::Received(reply)) = events.last() else {
        panic!("no ack, got {events:?}");
    };
    assert_eq!(
        reply.fields,
        ProtocolFields::SocketIo {
            event: String::new(),
            ack_id: Some(0),
        }
    );
}

#[test]
fn v2_binary_attachment_round_trip() {
    let runtime = runtime();
    let options = LegacyOptions {
        auto_join_root: true,
        ..LegacyOptions::default()
    };
    let server = TestLegacySocketIoServer::start(runtime.handle(), options).expect("server");
    let request = request(server.url(), "/", "");
    let (handle, mut stream) = open(&runtime, &request, SocketIoVersion::V2).expect("connect");
    collect_until(&runtime, &mut stream, is_connected);

    SocketIoEmitter::new(handle)
        .emit("file", &[Composer::Hex("cafe".to_string())], false)
        .expect("emit");
    let events = collect_until(&runtime, &mut stream, |event| {
        matches!(event, SessionEvent::Received(_))
    });

    // The echo can overtake the attachment frame on its way in.
    let frames = runtime.block_on(async {
        for _ in 0..100 {
            let frames = server.frames();
            if frames
                .iter()
                .any(|frame| matches!(frame, Received::Binary(_)))
            {
                return frames;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        server.frames()
    });
    assert!(
        frames.contains(&Received::Text(
            r#"451-["file",{"_placeholder":true,"num":0}]"#.to_string()
        )),
        "frames {frames:?}"
    );
    // Engine.IO 3 frames each attachment behind the `message` type byte.
    assert!(
        frames.contains(&Received::Binary(vec![4, 0xca, 0xfe])),
        "frames {frames:?}"
    );
    let Some(SessionEvent::Received(echo)) = events.last() else {
        panic!("no echo, got {events:?}");
    };
    assert_eq!(
        echo.fields,
        ProtocolFields::SocketIo {
            event: "file".to_string(),
            ack_id: None,
        }
    );
}

#[test]
fn auth_on_v2_is_refused_with_named_error() {
    let runtime = runtime();
    let request = request(
        "http://127.0.0.1:9".to_string(),
        "/",
        r#"{"token": "token-REDACTED-example"}"#,
    );

    let Err(error) = open(&runtime, &request, SocketIoVersion::V2) else {
        panic!("auth on V2 must be refused");
    };

    let TransportError::Protocol { detail } = error else {
        panic!("expected a protocol error, got {error:?}");
    };
    assert!(detail.contains("Socket.IO v2 cannot send an auth payload"));
    assert!(!detail.contains("token-REDACTED-example"));
}

#[test]
fn v4_behaviour_is_unchanged_by_default() {
    assert_eq!(SocketIoVersion::default(), SocketIoVersion::V4);
    let runtime = runtime();
    let server = TestSocketIoServer::start(runtime.handle()).expect("server");
    let payload = format!(r#"{{"token": "{GOOD_TOKEN}"}}"#);
    let request = request(server.url(), "admin", &payload);

    let (_handle, mut stream) =
        open(&runtime, &request, SocketIoVersion::default()).expect("connect");
    let events = collect_until(&runtime, &mut stream, is_connected);

    assert!(events.last().is_some_and(is_connected), "got {events:?}");
    assert_eq!(
        server.auth_payloads(),
        vec![serde_json::json!({ "token": GOOD_TOKEN })]
    );
}
