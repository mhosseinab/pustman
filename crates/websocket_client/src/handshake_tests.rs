use std::collections::BTreeMap;

use api_model::{Auth, ItemId, SessionEvent, WebSocketRequest};
use futures::StreamExt;
use http_engine::SendSettings;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::connect::{ConnectNetwork, connect};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn request(url: String) -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: "refused".to_string(),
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

/// A loopback server that answers every connection with `reply` (after reading what the
/// client sent first) and closes. Returns its `host:port`.
fn reply_server(runtime: &tokio::runtime::Runtime, reply: &'static [u8]) -> String {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("bind");
    let address = listener.local_addr().expect("address").to_string();
    runtime.spawn(async move {
        while let Ok((mut stream, _peer)) = listener.accept().await {
            let mut buffer = [0u8; 4096];
            let _read = stream.read(&mut buffer).await;
            if stream.write_all(reply).await.is_ok() {
                stream.flush().await.ok();
            }
        }
    });
    address
}

/// The error message the session reports, and that it then closes.
fn failure_message(runtime: &tokio::runtime::Runtime, url: String) -> String {
    let network = ConnectNetwork {
        settings: SendSettings::default(),
        secret_store: None,
        runtime: runtime.handle().clone(),
    };
    let (_handle, stream) = connect(&request(url), &[], network).expect("connect");
    let events: Vec<SessionEvent> = runtime.block_on(stream.collect());
    assert!(
        matches!(events.last(), Some(SessionEvent::Closed { .. })),
        "the session closes after a failed handshake: {events:?}"
    );
    events
        .iter()
        .find_map(|event| match event {
            SessionEvent::Error(error) => Some(error.message.clone()),
            _ => None,
        })
        .expect("an error event")
}

#[test]
fn non_101_reports_status_and_body() {
    let runtime = runtime();
    let address = reply_server(
        &runtime,
        b"HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: 17\r\n\r\norigin not listed",
    );

    let message = failure_message(&runtime, format!("ws://{address}/chat"));

    assert!(message.contains("HTTP 403"), "{message}");
    assert!(message.contains("origin not listed"), "{message}");
}

#[test]
fn tls_error_is_actionable() {
    let runtime = runtime();
    // A plain-text answer to the TLS ClientHello fails the TLS handshake.
    let address = reply_server(&runtime, b"HTTP/1.1 400 Bad Request\r\n\r\n");

    let message = failure_message(&runtime, format!("wss://{address}/chat"));

    assert!(message.contains("TLS handshake"), "{message}");
    assert!(
        message.contains("Add a CA certificate or disable verification"),
        "{message}"
    );
}
