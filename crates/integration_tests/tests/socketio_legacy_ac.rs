//! Socket.IO v2/v3 acceptance criteria: the same connect, emit-with-ack, listen
//! and disconnect flow `websocket_socketio_sessions.rs` proves for v4, against the in-process
//! Engine.IO 3 server, plus a server that drops pongs being reported as a timeout.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helper fns below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{CloseReason, ItemId, ProtocolFields, SecretValues, SessionEvent, SocketIoRequest};
use futures::StreamExt;
use http_engine::SendSettings;
use response_viewer::session_store::SessionStore;
use websocket_client::connect::ConnectNetwork;
use websocket_client::frames::Composer;
use websocket_client::socketio::{SocketIoStream, connect_socketio_version};
use websocket_client::socketio_emit::SocketIoEmitter;
use websocket_client::socketio_test_server_legacy::{LegacyOptions, TestLegacySocketIoServer};
use websocket_client::socketio_version::SocketIoVersion;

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

fn request(url: String) -> SocketIoRequest {
    SocketIoRequest {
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
    }
}

/// Events until `stop` matches one (inclusive), bounded so a broken session fails fast.
fn collect_until(
    runtime: &tokio::runtime::Runtime,
    stream: &mut SocketIoStream,
    stop: impl Fn(&[SessionEvent]) -> bool,
) -> Vec<SessionEvent> {
    runtime.block_on(async {
        let mut events = Vec::new();
        let collect = async {
            while let Some(event) = stream.next().await {
                events.push(event);
                if stop(&events) {
                    break;
                }
            }
        };
        let _elapsed = tokio::time::timeout(Duration::from_secs(10), collect).await;
        events
    })
}

fn received_fields(event: &SessionEvent) -> Option<&ProtocolFields> {
    match event {
        SessionEvent::Received(message) => Some(&message.fields),
        _ => None,
    }
}

fn is_closed(event: &SessionEvent) -> bool {
    matches!(event, SessionEvent::Closed { .. })
}

fn legacy_ac(version: SocketIoVersion) {
    let runtime = runtime();
    let options = LegacyOptions {
        auto_join_root: version == SocketIoVersion::V2,
        ..LegacyOptions::default()
    };
    let server = TestLegacySocketIoServer::start(runtime.handle(), options).expect("server");
    let (handle, mut stream) =
        connect_socketio_version(&request(server.url()), version, network(&runtime))
            .expect("connect");
    let mut events = collect_until(&runtime, &mut stream, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Connected { .. }))
    });
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Connected { .. })),
        "never connected: {events:?}"
    );
    assert!(
        server
            .queries()
            .first()
            .is_some_and(|q| q.contains("EIO=3"))
    );

    let emitter = SocketIoEmitter::new(handle.clone());
    let ack_id = emitter
        .emit("ack", &[Composer::Json(r#"{"n":1}"#.to_string())], true)
        .expect("emit")
        .expect("an ack id");
    // The legacy server echoes binary events: the echo is the listened event.
    emitter
        .emit("file", &[Composer::Hex("cafe".to_string())], false)
        .expect("emit binary");
    let ack_fields = ProtocolFields::SocketIo {
        event: String::new(),
        ack_id: Some(ack_id),
    };
    let news_fields = ProtocolFields::SocketIo {
        event: "file".to_string(),
        ack_id: None,
    };
    events.extend(collect_until(&runtime, &mut stream, |events| {
        let has = |fields: &ProtocolFields| {
            events
                .iter()
                .any(|event| received_fields(event) == Some(fields))
        };
        has(&ack_fields) && has(&news_fields)
    }));

    handle.disconnect();
    events.extend(collect_until(&runtime, &mut stream, |events| {
        events.last().is_some_and(is_closed)
    }));

    let mut log = SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for event in events {
            log.push(event).await.expect("push");
        }
    });
    let rows = log.events();
    assert!(
        rows.iter()
            .any(|event| received_fields(event) == Some(&ack_fields)),
        "the ack must land in the Message log, got {rows:?}"
    );
    assert!(
        rows.iter()
            .any(|event| received_fields(event) == Some(&news_fields)),
        "the listened event must land in the Message log, got {rows:?}"
    );
    assert!(
        matches!(
            rows.last(),
            Some(SessionEvent::Closed {
                reason: CloseReason::Client,
                ..
            })
        ),
        "the session must end with a client close, got {rows:?}"
    );
}

#[test]
fn socketio_v2_ac() {
    legacy_ac(SocketIoVersion::V2);
}

#[test]
fn socketio_v3_ac() {
    legacy_ac(SocketIoVersion::V3);
}

#[test]
fn legacy_server_that_drops_pongs_is_reported_as_a_timeout() {
    for version in [SocketIoVersion::V2, SocketIoVersion::V3] {
        let runtime = runtime();
        let options = LegacyOptions {
            ping_interval_ms: 50,
            ping_timeout_ms: 100,
            answer_pings: false,
            auto_join_root: version == SocketIoVersion::V2,
        };
        let server = TestLegacySocketIoServer::start(runtime.handle(), options).expect("server");
        let (_handle, mut stream) =
            connect_socketio_version(&request(server.url()), version, network(&runtime))
                .expect("connect");
        let events = collect_until(&runtime, &mut stream, |events| {
            events.last().is_some_and(is_closed)
        });
        let error = events.iter().find_map(|event| match event {
            SessionEvent::Error(error) => Some(error.message.clone()),
            _ => None,
        });
        assert!(
            error.is_some_and(|error| error.contains("did not answer a ping")),
            "{version:?}: expected a ping timeout, got {events:?}"
        );
        assert!(events.last().is_some_and(is_closed), "got {events:?}");
    }
}
