use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use api_model::{
    Auth, CloseReason, ItemId, Message, Payload, ProtocolFields, RequestSettings, SessionEvent,
    SessionMessageKind, WebSocketOpcode, WebSocketRequest,
};
use futures::StreamExt;
use http_engine::SendSettings;
use tokio::net::TcpListener;

use super::{SettingsSessionStream, WebSocketSettings, connect_with_settings};
use crate::connect::ConnectNetwork;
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

/// The request with `settings` saved in its settings field, as the editor stores them.
fn request(url: String, settings: WebSocketSettings) -> WebSocketRequest {
    let mut saved = RequestSettings::default();
    settings.save_to(&mut saved);
    WebSocketRequest {
        id: ItemId::new(),
        name: "settings".to_string(),
        url,
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: Some(saved),
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn open(
    runtime: &tokio::runtime::Runtime,
    url: String,
    settings: WebSocketSettings,
) -> (super::SettingsSessionHandle, SettingsSessionStream) {
    let request = request(url, settings);
    let loaded = WebSocketSettings::from_request_settings(request.settings.as_ref());
    assert_eq!(loaded, settings, "settings survive saving with the request");
    connect_with_settings(&request, &[], network(runtime), loaded).expect("connect")
}

/// A loopback listener that counts connections. `hold` keeps each socket open without
/// answering; otherwise it is dropped at once, so every handshake is lost.
fn raw_listener(runtime: &tokio::runtime::Runtime, hold: bool) -> (String, Arc<AtomicUsize>) {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("bind");
    let address = listener.local_addr().expect("address");
    let accepted = Arc::new(AtomicUsize::new(0));
    runtime.spawn({
        let accepted = accepted.clone();
        async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                accepted.fetch_add(1, Ordering::SeqCst);
                if hold {
                    held.push(stream);
                }
            }
        }
    });
    (format!("ws://{address}/"), accepted)
}

fn collect_until_closed(
    runtime: &tokio::runtime::Runtime,
    stream: &mut SettingsSessionStream,
) -> Vec<SessionEvent> {
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(20), async {
            let mut events = Vec::new();
            while let Some(event) = stream.next().await {
                let closed = matches!(event, SessionEvent::Closed { .. });
                events.push(event);
                if closed {
                    break;
                }
            }
            events
        })
        .await
        .expect("session ends in time")
    })
}

fn errors(events: &[SessionEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Error(error) => Some(error.message.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn handshake_times_out_after_setting() {
    let runtime = runtime();
    let (url, _accepted) = raw_listener(&runtime, true);
    let settings = WebSocketSettings {
        handshake_timeout: Some(Duration::from_millis(200)),
        ..WebSocketSettings::default()
    };
    let started = Instant::now();
    let (_handle, mut stream) = open(&runtime, url, settings);
    let events = collect_until_closed(&runtime, &mut stream);

    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the default send timeout was used"
    );
    assert_eq!(errors(&events).len(), 1, "{events:?}");
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Lost
        })
    ));
}

#[test]
fn oversize_message_closes_with_named_error() {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("server");
    let settings = WebSocketSettings {
        max_message_size: Some(8),
        ..WebSocketSettings::default()
    };
    let (handle, mut stream) = open(&runtime, server.url("/"), settings);
    handle.send(Message {
        at: 0,
        kind: SessionMessageKind::Text,
        size: 32,
        payload: Payload::Inline(vec![b'x'; 32]),
        fields: ProtocolFields::WebSocket {
            opcode: WebSocketOpcode::Text,
        },
    });
    let events = collect_until_closed(&runtime, &mut stream);

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::Received(_))),
        "the oversize message must not reach the log"
    );
    let errors = errors(&events);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors
            .iter()
            .all(|error| error.starts_with("Message too large")
                && error.contains("maximum message size of 8 bytes")),
        "{errors:?}"
    );
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Client
        })
    ));
}

#[test]
fn reconnect_attempts_zero_means_no_reconnect() {
    let runtime = runtime();
    let (url, accepted) = raw_listener(&runtime, false);
    let (_handle, mut stream) = open(&runtime, url, WebSocketSettings::default());
    let events = collect_until_closed(&runtime, &mut stream);

    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    assert!(
        !errors(&events)
            .iter()
            .any(|error| error.contains("Reconnecting"))
    );
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Lost
        })
    ));
}

#[test]
fn reconnects_up_to_limit_and_logs_each() {
    let runtime = runtime();
    let (url, accepted) = raw_listener(&runtime, false);
    let settings = WebSocketSettings {
        reconnect_attempts: 2,
        ..WebSocketSettings::default()
    };
    let (_handle, mut stream) = open(&runtime, url, settings);
    let events = collect_until_closed(&runtime, &mut stream);

    assert_eq!(accepted.load(Ordering::SeqCst), 3);
    let notices: Vec<String> = errors(&events)
        .into_iter()
        .filter(|error| error.contains("Reconnecting"))
        .collect();
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(
        notices
            .first()
            .is_some_and(|n| n.contains("attempt 1 of 2"))
    );
    assert!(notices.get(1).is_some_and(|n| n.contains("attempt 2 of 2")));
    let closes = events
        .iter()
        .filter(|event| matches!(event, SessionEvent::Closed { .. }))
        .count();
    assert_eq!(closes, 1, "only the final close reaches the stream");
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Lost
        })
    ));
}
