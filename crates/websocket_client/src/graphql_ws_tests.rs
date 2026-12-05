use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use api_model::{Auth, CloseReason, ItemId, SessionEvent, WebSocketRequest};
use futures::{SinkExt, StreamExt};
use http_engine::SendSettings;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::HeaderValue;

use super::{GRAPHQL_TRANSPORT_WS, GraphqlSubscription, GraphqlWsStream, subscribe_graphql};
use crate::connect::ConnectNetwork;

#[derive(Clone, Copy)]
enum Script {
    NextThenComplete,
    Error,
    NeverAck,
    PingFirst,
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

/// A one-connection `graphql-transport-ws` server; sets `ponged` when it sees a pong.
fn start_server(
    runtime: &tokio::runtime::Runtime,
    script: Script,
    ponged: Arc<AtomicBool>,
) -> String {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("bind");
    let address = listener.local_addr().expect("address");
    runtime.spawn(async move {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        #[allow(clippy::result_large_err)]
        let callback = |_: &Request, mut response: Response| {
            response.headers_mut().insert(
                "sec-websocket-protocol",
                HeaderValue::from_static(GRAPHQL_TRANSPORT_WS),
            );
            Ok(response)
        };
        let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
            return;
        };
        let send = |value: Value| Frame::text(value.to_string());
        while let Some(Ok(frame)) = socket.next().await {
            let Ok(text) = frame.to_text() else { continue };
            let Ok(value) = serde_json::from_str::<Value>(text) else {
                continue;
            };
            match (value["type"].as_str(), script) {
                (Some("connection_init"), Script::NeverAck) => {}
                (Some("connection_init"), Script::PingFirst) => {
                    socket.send(send(json!({"type": "ping"}))).await.ok();
                }
                (Some("pong"), _) => {
                    ponged.store(true, Ordering::SeqCst);
                    socket
                        .send(send(json!({"type": "connection_ack"})))
                        .await
                        .ok();
                }
                (Some("connection_init"), _) => {
                    socket
                        .send(send(json!({"type": "connection_ack"})))
                        .await
                        .ok();
                }
                (Some("subscribe"), Script::Error) => {
                    let error = json!({"id": "1", "type": "error",
                        "payload": [{"message": "Cannot query field \"nope\""}]});
                    socket.send(send(error)).await.ok();
                }
                (Some("subscribe"), _) => {
                    for count in 1..=2 {
                        let next = json!({"id": "1", "type": "next",
                            "payload": {"data": {"count": count}}});
                        socket.send(send(next)).await.ok();
                    }
                    socket
                        .send(send(json!({"id": "1", "type": "complete"})))
                        .await
                        .ok();
                }
                _ => {}
            }
        }
    });
    format!("ws://{address}/graphql")
}

fn request(url: String) -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: "subscription".to_string(),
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

fn subscribe(
    runtime: &tokio::runtime::Runtime,
    script: Script,
    ack_timeout: Duration,
) -> (Vec<SessionEvent>, Arc<AtomicBool>) {
    let ponged = Arc::new(AtomicBool::new(false));
    let url = start_server(runtime, script, ponged.clone());
    let network = ConnectNetwork {
        settings: SendSettings::default(),
        secret_store: None,
        runtime: runtime.handle().clone(),
    };
    let subscription = GraphqlSubscription {
        query: "subscription { count }".to_string(),
        ..Default::default()
    };
    let (_handle, mut stream) =
        subscribe_graphql(&request(url), &[], subscription, ack_timeout, network)
            .expect("subscribe");
    (collect(runtime, &mut stream), ponged)
}

fn collect(runtime: &tokio::runtime::Runtime, stream: &mut GraphqlWsStream) -> Vec<SessionEvent> {
    runtime.block_on(async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let last = matches!(event, SessionEvent::Closed { .. });
            events.push(event);
            if last {
                break;
            }
        }
        events
    })
}

fn received_bodies(events: &[SessionEvent]) -> Vec<Value> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Received(message) => serde_json::from_slice(message.payload.bytes()).ok(),
            _ => None,
        })
        .collect()
}

#[test]
fn subscribe_receives_next_messages_then_complete() {
    let runtime = runtime();
    let (events, _) = subscribe(&runtime, Script::NextThenComplete, Duration::from_secs(5));

    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Connected { .. }))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Sent(_)))
    );
    assert_eq!(
        received_bodies(&events),
        vec![json!({"data": {"count": 1}}), json!({"data": {"count": 2}})]
    );
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Closed { reason: CloseReason::Server { reason, .. } }) if reason == "complete"
    ));
}

#[test]
fn server_error_ends_subscription_with_message() {
    let runtime = runtime();
    let (events, _) = subscribe(&runtime, Script::Error, Duration::from_secs(5));

    let error = events.iter().find_map(|event| match event {
        SessionEvent::Error(error) => Some(error.message.clone()),
        _ => None,
    });
    assert!(
        error.is_some_and(|message| message.contains("Cannot query field \"nope\"")),
        "{events:?}"
    );
    assert!(received_bodies(&events).is_empty());
    assert!(matches!(events.last(), Some(SessionEvent::Closed { .. })));
}

#[test]
fn connection_ack_timeout_is_reported() {
    let runtime = runtime();
    let (events, _) = subscribe(&runtime, Script::NeverAck, Duration::from_millis(300));

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::Connected { .. }))
    );
    let error = events.iter().find_map(|event| match event {
        SessionEvent::Error(error) => Some(error.message.clone()),
        _ => None,
    });
    assert!(
        error.is_some_and(|message| message.contains("connection_ack")),
        "{events:?}"
    );
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Client
        })
    ));
}

#[test]
fn ping_is_answered_with_pong() {
    let runtime = runtime();
    let (events, ponged) = subscribe(&runtime, Script::PingFirst, Duration::from_secs(5));

    assert!(ponged.load(Ordering::SeqCst));
    assert_eq!(received_bodies(&events).len(), 2);
}
