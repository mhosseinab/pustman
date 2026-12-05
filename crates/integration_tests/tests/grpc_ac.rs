//! PRD §5.6 AC and the gRPC exit criterion: a gRPC call by server reflection, the same call
//! by imported `.proto` when reflection is off, and all four call kinds completing OK.
// The helpers below are test code outside `#[test]` fns, where clippy's test allowance
// does not reach.
#![allow(clippy::expect_used)]

use std::path::PathBuf;
use std::time::Duration;

use api_model::{Auth, CloseReason, GrpcRequest, ItemId, NetworkSettings, SessionEvent};
use futures::StreamExt as _;
use grpc_client::descriptors::{self, DescriptorSource, MethodKind, methods};
use grpc_client::reflection::load_for_request;
use grpc_client::streaming::{GrpcStreamEvents, start_stream};
use grpc_client::test_server::{Reflection, TestServer};
use grpc_client::unary::{GrpcResponse, call_unary};
use prost_reflect::DescriptorPool;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../grpc_client/tests/fixtures")
}

fn request(server: &TestServer, service: &str, method: &str, message: &str) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: "grpc ac".into(),
        target: server.address().to_string(),
        service: service.into(),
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

fn say_hello(server: &TestServer) -> GrpcRequest {
    request(
        server,
        "helloworld.Greeter",
        "SayHello",
        r#"{"name":"Ada"}"#,
    )
}

fn header<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn assert_hello_ok(response: &GrpcResponse) {
    assert_eq!(response.status.code, 0);
    assert_eq!(response.status.code_name, "OK");
    let message: serde_json::Value = serde_json::from_slice(
        response
            .message_json
            .as_deref()
            .expect("a reply message")
            .as_bytes(),
    )
    .expect("the reply is JSON");
    assert_eq!(message["message"], "Hello Ada");
    assert_eq!(
        header(&response.headers, "content-type"),
        Some("application/grpc")
    );
    assert_eq!(header(&response.trailers, "grpc-status"), Some("0"));
}

#[tokio::test]
async fn grpc_reflection_ac() {
    let server = TestServer::start(Reflection::V1).await.expect("server");
    let call = say_hello(&server);
    let pool = load_for_request(&call, &NetworkSettings::default(), None)
        .await
        .expect("reflection loads");

    let listed = methods(&pool);
    assert!(
        listed
            .iter()
            .any(|method| method.service == "helloworld.Greeter"
                && method.method == "SayHello"
                && method.kind == MethodKind::Unary),
        "{listed:?}"
    );

    let response = call_unary(&call, &pool, &NetworkSettings::default(), None)
        .await
        .expect("the call completes");
    assert_hello_ok(&response);
}

#[tokio::test]
async fn grpc_proto_import_ac() {
    let server = TestServer::start(Reflection::Off).await.expect("server");
    let call = say_hello(&server);
    let error = load_for_request(&call, &NetworkSettings::default(), None)
        .await
        .expect_err("reflection is off");
    assert_eq!(
        error.to_string(),
        "Server reflection not available — import .proto files"
    );

    let imported = descriptors::load(&DescriptorSource::ProtoFiles {
        files: vec![fixtures().join("protos/helloworld.proto")],
        import_paths: vec![fixtures().join("protos")],
    })
    .expect("helloworld.proto compiles");
    let response = call_unary(&call, &imported, &NetworkSettings::default(), None)
        .await
        .expect("the call completes");
    assert_hello_ok(&response);
}

/// Events up to and including `Closed`.
async fn until_closed(events: &mut GrpcStreamEvents) -> Vec<SessionEvent> {
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), events.next())
            .await
            .expect("an event within 10s")
            .expect("the stream has not ended");
        let closed = matches!(event, SessionEvent::Closed { .. });
        seen.push(event);
        if closed {
            return seen;
        }
    }
}

fn count_sent(events: &[SessionEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, SessionEvent::Sent(_)))
        .count()
}

fn count_received(events: &[SessionEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, SessionEvent::Received(_)))
        .count()
}

struct StreamCase<'a> {
    method: &'a str,
    first: &'a str,
    pings: &'a [&'a str],
    sent: usize,
    received: usize,
}

/// One streaming call to `streaming.Echo/<method>`: sends `pings` after the opening
/// message, half-closes, and asserts it ends OK with the expected message counts.
async fn assert_stream_completes_ok(
    server: &TestServer,
    pool: &DescriptorPool,
    case: StreamCase<'_>,
) {
    let method = case.method;
    let (handle, mut events) = start_stream(
        &request(server, "streaming.Echo", method, case.first),
        pool,
        &NetworkSettings::default(),
        None,
    )
    .expect("the stream starts");
    for ping in case.pings {
        handle
            .send(&format!(r#"{{"payload":"{ping}"}}"#))
            .expect("send");
    }
    handle.half_close();
    let seen = until_closed(&mut events).await;
    assert!(
        matches!(
            seen.last(),
            Some(SessionEvent::Closed {
                reason: CloseReason::Server { code: Some(0), .. }
            })
        ),
        "{method}: {seen:?}"
    );
    assert_eq!(count_sent(&seen), case.sent, "{method} sent");
    assert_eq!(count_received(&seen), case.received, "{method} received");
    let end = events.end().expect("a final status");
    assert_eq!(end.status.code, 0, "{method}");
    assert_eq!(end.status.code_name, "OK", "{method}");
}

#[tokio::test]
async fn grpc_all_four_kinds_ac() {
    let server = TestServer::start(Reflection::V1).await.expect("server");
    let pool = load_for_request(
        &request(&server, "streaming.Echo", "Unary", ""),
        &NetworkSettings::default(),
        None,
    )
    .await
    .expect("reflection loads");

    let unary = call_unary(
        &request(&server, "streaming.Echo", "Unary", r#"{"payload":"u"}"#),
        &pool,
        &NetworkSettings::default(),
        None,
    )
    .await
    .expect("the unary call completes");
    assert_eq!(unary.status.code, 0);
    assert_eq!(unary.status.code_name, "OK");
    let reply: serde_json::Value =
        serde_json::from_slice(unary.message_json.as_deref().expect("a reply").as_bytes())
            .expect("JSON");
    assert_eq!(reply, serde_json::json!({"payload": "u"}));

    let cases = [
        StreamCase {
            method: "ServerStream",
            first: r#"{"payload":"s"}"#,
            pings: &[],
            sent: 1,
            received: 3,
        },
        StreamCase {
            method: "ClientStream",
            first: "",
            pings: &["a", "b", "c"],
            sent: 3,
            received: 1,
        },
        StreamCase {
            method: "Bidi",
            first: "",
            pings: &["x", "y"],
            sent: 2,
            received: 2,
        },
    ];
    for case in cases {
        assert_stream_completes_ok(&server, &pool, case).await;
    }
}
