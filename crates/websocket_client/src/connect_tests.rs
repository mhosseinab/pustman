use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Auth, ItemId, KeyValue, SessionEvent, WebSocketRequest};
use futures::StreamExt;
use http_engine::SendSettings;

use super::{ConnectNetwork, connect};
use crate::test_echo_server::TestEchoServer;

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

fn row(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.to_string(),
        value: Some(value.to_string()),
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    }
}

fn request(url: String) -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: "echo".to_string(),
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

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[test]
fn connects_with_headers_and_subprotocol() {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("server");
    let mut request = request(server.url("/chat"));
    request.headers = vec![row("X-Trace", "trace-1")];
    request.params = vec![row("room", "42")];
    request.subprotocols = vec!["chat.v2".to_string(), "chat.v1".to_string()];

    let (_handle, mut stream) = connect(&request, &[], network(&runtime)).expect("connect");
    let (connecting, connected) = runtime.block_on(async {
        let first = stream.next().await;
        let second = stream.next().await;
        (first, second)
    });

    assert!(matches!(connecting, Some(SessionEvent::Connecting { .. })));
    let Some(SessionEvent::Connected { details }) = connected else {
        panic!("expected Connected, got {connected:?}");
    };
    assert_eq!(details.response_status, Some(101));
    assert_eq!(details.protocol.as_deref(), Some("chat.v2"));
    assert_eq!(
        header(&details.response_headers, "upgrade"),
        Some("websocket")
    );
    let upgrades = server.upgrades();
    let upgrade = upgrades.first().expect("one upgrade");
    assert_eq!(header(upgrade, "x-trace"), Some("trace-1"));
    assert_eq!(
        header(upgrade, "sec-websocket-protocol"),
        Some("chat.v2, chat.v1")
    );
}

#[test]
fn bearer_auth_sent_on_upgrade() {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("server");
    let mut request = request(server.url("/"));
    request.auth = Auth::Bearer {
        token: Some("token-REDACTED-example".to_string()),
        extra: BTreeMap::new(),
    };

    let (_handle, mut stream) = connect(&request, &[], network(&runtime)).expect("connect");
    let connected = runtime.block_on(async {
        stream.next().await;
        stream.next().await
    });

    assert!(matches!(connected, Some(SessionEvent::Connected { .. })));
    let upgrades = server.upgrades();
    let upgrade = upgrades.first().expect("one upgrade");
    assert_eq!(
        header(upgrade, "authorization"),
        Some("Bearer token-REDACTED-example")
    );
}

#[test]
fn dropping_stream_closes_connection() {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("server");
    let request = request(server.url("/"));

    let (_handle, mut stream) = connect(&request, &[], network(&runtime)).expect("connect");
    let connected = runtime.block_on(async {
        stream.next().await;
        stream.next().await
    });
    assert!(matches!(connected, Some(SessionEvent::Connected { .. })));
    assert_eq!(server.closed_connections(), 0);

    drop(stream);

    let closed = runtime.block_on(async {
        for _ in 0..200 {
            if server.closed_connections() == 1 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    });
    assert!(closed, "the server never saw the connection close");
}
