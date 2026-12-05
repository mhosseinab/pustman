use std::collections::BTreeMap;

use api_model::{CloseReason, ItemId, SessionEvent, SocketIoRequest};
use futures::StreamExt;
use http_engine::SendSettings;

use super::{SocketIoStream, connect_socketio};
use crate::connect::ConnectNetwork;
use crate::test_socketio_server::{GOOD_TOKEN, TestSocketIoServer};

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

/// Every event up to and including `Closed`, or up to `Connected` when `until_connected`.
fn collect(
    runtime: &tokio::runtime::Runtime,
    stream: &mut SocketIoStream,
    until_connected: bool,
) -> Vec<SessionEvent> {
    runtime.block_on(async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let last = matches!(event, SessionEvent::Closed { .. })
                || (until_connected && matches!(event, SessionEvent::Connected { .. }));
            events.push(event);
            if last {
                break;
            }
        }
        events
    })
}

#[test]
fn connects_to_namespace_with_auth_payload() {
    let runtime = runtime();
    let server = TestSocketIoServer::start(runtime.handle()).expect("server");
    let payload = format!(r#"{{"token": "{GOOD_TOKEN}", "room": 7}}"#);
    let request = request(server.url(), "admin", &payload);

    let (handle, mut stream) = connect_socketio(&request, network(&runtime)).expect("connect");
    let events = collect(&runtime, &mut stream, true);

    assert!(matches!(
        events.first(),
        Some(SessionEvent::Connecting { .. })
    ));
    assert!(
        matches!(events.last(), Some(SessionEvent::Connected { .. })),
        "expected connect, got {events:?}"
    );
    assert_eq!(handle.namespace(), "/admin");
    assert_eq!(
        server.auth_payloads(),
        vec![serde_json::json!({"token": GOOD_TOKEN, "room": 7})]
    );
}

#[test]
fn rejected_auth_emits_connect_error() {
    let runtime = runtime();
    let server = TestSocketIoServer::start(runtime.handle()).expect("server");
    let request = request(server.url(), "/admin", r#"{"token": "wrong"}"#);

    let (_handle, mut stream) = connect_socketio(&request, network(&runtime)).expect("connect");
    let events = collect(&runtime, &mut stream, false);

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::Connected { .. })),
        "a rejected socket must not log connect: {events:?}"
    );
    let error = events.iter().find_map(|event| match event {
        SessionEvent::Error(error) => Some(error.message.clone()),
        _ => None,
    });
    let error = error.expect("a connect_error row");
    assert!(error.starts_with("connect_error"), "{error}");
    assert!(error.contains("invalid token"), "{error}");
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Server { .. }
        })
    ));
}

#[test]
fn server_disconnect_reports_reason() {
    let runtime = runtime();
    let server = TestSocketIoServer::start(runtime.handle()).expect("server");
    let request = request(server.url(), "/kick", "");

    let (_handle, mut stream) = connect_socketio(&request, network(&runtime)).expect("connect");
    let events = collect(&runtime, &mut stream, false);

    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Connected { .. })),
        "{events:?}"
    );
    let Some(SessionEvent::Closed {
        reason: CloseReason::Server { reason, .. },
    }) = events.last()
    else {
        panic!("expected a server close, got {events:?}");
    };
    assert_eq!(reason, "io server disconnect");
}
