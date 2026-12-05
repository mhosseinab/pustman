use std::path::PathBuf;
use std::time::Duration;

use api_model::{
    Auth, CloseReason, GrpcRequest, ItemId, NetworkSettings, ProtocolFields, SessionEvent,
};
use prost_reflect::DescriptorPool;

use super::*;
use crate::descriptors::{DescriptorSource, load};
use crate::test_server::{Reflection, TestServer};

fn fixture_pool() -> DescriptorPool {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    load(&DescriptorSource::ProtoFiles {
        files: vec![
            fixtures.join("protos/helloworld.proto"),
            fixtures.join("protos/streaming.proto"),
        ],
        import_paths: vec![fixtures.join("protos"), fixtures.join("include")],
    })
    .expect("the fixture protos compile")
}

fn request(server: &TestServer, method: &str, message: &str) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: "stream".into(),
        target: server.address().to_string(),
        service: "streaming.Echo".into(),
        method: method.into(),
        message: message.into(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: Default::default(),
        extra: Default::default(),
    }
}

async fn next(events: &mut GrpcStreamEvents) -> SessionEvent {
    tokio::time::timeout(Duration::from_secs(10), events.next())
        .await
        .expect("an event within 10s")
        .expect("the stream has not ended")
}

/// Events up to and including `Closed`.
async fn rest(events: &mut GrpcStreamEvents) -> Vec<SessionEvent> {
    let mut seen = Vec::new();
    loop {
        let event = next(events).await;
        let closed = matches!(event, SessionEvent::Closed { .. });
        seen.push(event);
        if closed {
            return seen;
        }
    }
}

/// `(index, json)` of each received message.
fn received(events: &[SessionEvent]) -> Vec<(u64, serde_json::Value)> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Received(message) => {
                let ProtocolFields::Grpc { message_index } = message.fields else {
                    panic!("a gRPC message carries gRPC fields");
                };
                let json = serde_json::from_slice(message.payload.bytes()).expect("JSON payload");
                Some((message_index, json))
            }
            _ => None,
        })
        .collect()
}

fn sent_indices(events: &[SessionEvent]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Sent(Message {
                fields: ProtocolFields::Grpc { message_index },
                ..
            }) => Some(*message_index),
            _ => None,
        })
        .collect()
}

fn ok_close(events: &[SessionEvent]) -> bool {
    matches!(
        events.last(),
        Some(SessionEvent::Closed {
            reason: CloseReason::Server { code: Some(0), .. }
        })
    )
}

#[tokio::test]
async fn server_streaming_receives_indexed_messages() {
    let server = TestServer::start(Reflection::Off).await.expect("server");
    let (_handle, mut events) = start_stream(
        &request(&server, "ServerStream", r#"{"payload":"p"}"#),
        &fixture_pool(),
        &NetworkSettings::default(),
        None,
    )
    .expect("the stream starts");

    let events_seen = {
        let mut all = vec![next(&mut events).await];
        all.extend(rest(&mut events).await);
        all
    };
    assert!(matches!(events_seen[0], SessionEvent::Connecting { .. }));
    assert_eq!(sent_indices(&events_seen), vec![0]);
    assert_eq!(
        received(&events_seen),
        vec![
            (0, serde_json::json!({"payload": "p-0"})),
            (1, serde_json::json!({"payload": "p-1"})),
            (2, serde_json::json!({"payload": "p-2"})),
        ]
    );
    assert!(ok_close(&events_seen), "{events_seen:?}");
    let end = events.end().expect("a final status");
    assert_eq!(end.status.code_name, "OK");
    assert!(events.next().await.is_none(), "nothing after Closed");
}

#[tokio::test]
async fn client_streaming_half_close_returns_response() {
    let server = TestServer::start(Reflection::Off).await.expect("server");
    let (handle, mut events) = start_stream(
        &request(&server, "ClientStream", ""),
        &fixture_pool(),
        &NetworkSettings::default(),
        None,
    )
    .expect("the stream starts");

    for payload in ["a", "b", "c"] {
        handle
            .send(&format!(r#"{{"payload":"{payload}"}}"#))
            .expect("send");
    }
    handle.half_close();
    assert!(matches!(
        handle.send(r#"{"payload":"late"}"#),
        Err(GrpcStreamError::Closed)
    ));

    let seen = rest(&mut events).await;
    assert_eq!(sent_indices(&seen), vec![0, 1, 2]);
    assert_eq!(
        received(&seen),
        vec![(0, serde_json::json!({"payload": "a,b,c"}))]
    );
    assert!(ok_close(&seen), "{seen:?}");
    assert_eq!(events.end().expect("a final status").status.code, 0);
}

#[tokio::test]
async fn bidi_interleaves_send_and_receive() {
    let server = TestServer::start(Reflection::Off).await.expect("server");
    let (handle, mut events) = start_stream(
        &request(&server, "Bidi", ""),
        &fixture_pool(),
        &NetworkSettings::default(),
        None,
    )
    .expect("the stream starts");
    assert!(matches!(
        next(&mut events).await,
        SessionEvent::Connecting { .. }
    ));

    let mut order = Vec::new();
    for (index, payload) in ["x", "y"].into_iter().enumerate() {
        handle
            .send(&format!(r#"{{"payload":"{payload}"}}"#))
            .expect("send");
        // The echo arrives before the next send: the two directions interleave.
        loop {
            match next(&mut events).await {
                SessionEvent::Sent(_) => order.push(format!("sent {index}")),
                SessionEvent::Connected { .. } => {}
                SessionEvent::Received(message) => {
                    assert_eq!(
                        message.fields,
                        ProtocolFields::Grpc {
                            message_index: index as u64
                        }
                    );
                    let json: serde_json::Value =
                        serde_json::from_slice(message.payload.bytes()).expect("JSON");
                    assert_eq!(json, serde_json::json!({ "payload": payload }));
                    order.push(format!("received {index}"));
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }
    assert_eq!(order, ["sent 0", "received 0", "sent 1", "received 1"]);

    handle.half_close();
    let seen = rest(&mut events).await;
    assert!(ok_close(&seen), "{seen:?}");
}

#[tokio::test]
async fn cancel_reports_cancelled_status() {
    let server = TestServer::start(Reflection::Off).await.expect("server");
    let (handle, mut events) = start_stream(
        &request(&server, "Bidi", ""),
        &fixture_pool(),
        &NetworkSettings::default(),
        None,
    )
    .expect("the stream starts");
    handle.send(r#"{"payload":"x"}"#).expect("send");
    loop {
        if let SessionEvent::Received(_) = next(&mut events).await {
            break;
        }
    }

    handle.cancel();
    let seen = rest(&mut events).await;
    assert!(
        matches!(
            seen.last(),
            Some(SessionEvent::Closed {
                reason: CloseReason::Client
            })
        ),
        "{seen:?}"
    );
    let end = events.end().expect("a final status");
    assert_eq!(end.status.code_name, "CANCELLED");
    assert_eq!(end.status.code, 1);
    assert!(matches!(
        handle.send(r#"{"payload":"late"}"#),
        Err(GrpcStreamError::Closed)
    ));
}
