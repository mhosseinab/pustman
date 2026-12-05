use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use api_model::{Auth, GrpcRequest, ItemId, KeyValue, NetworkSettings};
use futures::future::BoxFuture;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, Value};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tonic::body::Body;
use tonic::codegen::{Service, http};
use tonic::server::{Grpc, UnaryService};
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Code, Request, Response, Status};
use tonic_types::{ErrorDetails, StatusExt as _};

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

fn request(target: SocketAddr, service: &str, method: &str, message: &str) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: "call".into(),
        target: target.to_string(),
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

fn metadata(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.into(),
        value: Some(value.into()),
        description: None,
        enabled: true,
        extra: Default::default(),
    }
}

fn find<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

type Behavior = Arc<
    dyn Fn(
            Request<DynamicMessage>,
            MessageDescriptor,
        ) -> BoxFuture<'static, Result<Response<DynamicMessage>, Status>>
        + Send
        + Sync,
>;

/// A server whose every unary method runs `behavior`; dropping it stops it.
struct ScriptedServer {
    address: SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for ScriptedServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn scripted(behavior: Behavior) -> ScriptedServer {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port");
    let address = listener.local_addr().expect("a bound address");
    let router = ScriptedRouter {
        pool: fixture_pool(),
        behavior,
    };
    let task = tokio::spawn(async move {
        Server::builder()
            .serve_with_incoming(router, TcpIncoming::from(listener))
            .await
            .expect("the scripted server runs");
    });
    ScriptedServer { address, task }
}

#[derive(Clone)]
struct ScriptedRouter {
    pool: DescriptorPool,
    behavior: Behavior,
}

impl Service<http::Request<Body>> for ScriptedRouter {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = BoxFuture<'static, Result<http::Response<Body>, Infallible>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<Body>) -> Self::Future {
        let path = request.uri().path().to_string();
        let method = path
            .strip_prefix('/')
            .and_then(|path| path.split_once('/'))
            .and_then(|(service, method)| {
                self.pool
                    .get_service_by_name(service)?
                    .methods()
                    .find(|candidate| candidate.name() == method)
            });
        let Some(method) = method else {
            return futures::future::ready(Ok(Status::unimplemented(path).into_http())).boxed();
        };
        let handler = ScriptedHandler {
            output: method.output(),
            behavior: self.behavior.clone(),
        };
        async move {
            let mut grpc = Grpc::new(DynamicCodec::new(method.input()));
            Ok(grpc.unary(handler, request).await)
        }
        .boxed()
    }
}

struct ScriptedHandler {
    output: MessageDescriptor,
    behavior: Behavior,
}

impl UnaryService<DynamicMessage> for ScriptedHandler {
    type Response = DynamicMessage;
    type Future = BoxFuture<'static, Result<Response<DynamicMessage>, Status>>;

    fn call(&mut self, request: Request<DynamicMessage>) -> Self::Future {
        (self.behavior)(request, self.output.clone())
    }
}

fn pong(output: MessageDescriptor) -> DynamicMessage {
    let mut reply = DynamicMessage::new(output);
    reply.set_field_by_name("payload", Value::String("pong".into()));
    reply
}

#[tokio::test]
async fn say_hello_returns_ok_0_with_headers_and_trailers() {
    let server = TestServer::start(Reflection::Off)
        .await
        .expect("server starts");
    let pool = fixture_pool();
    let call = request(
        server.address(),
        "helloworld.Greeter",
        "SayHello",
        r#"{"name": "Ada"}"#,
    );

    let response = call_unary(&call, &pool, &NetworkSettings::default(), None)
        .await
        .expect("the call completes");

    assert_eq!(response.status.code, 0);
    assert_eq!(response.status.code_name, "OK");
    assert_eq!(response.status.details_json, None);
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
        find(&response.headers, "content-type"),
        Some("application/grpc")
    );
    assert_eq!(find(&response.trailers, "grpc-status"), Some("0"));
}

#[tokio::test]
async fn deadline_exceeded_maps_status_4() {
    let server = scripted(Arc::new(|_request, output| {
        async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(Response::new(pong(output)))
        }
        .boxed()
    }))
    .await;
    let pool = fixture_pool();
    let mut call = request(
        server.address,
        "streaming.Echo",
        "Unary",
        r#"{"payload": "ping"}"#,
    );
    call.deadline_ms = Some(50);

    let response = call_unary(&call, &pool, &NetworkSettings::default(), None)
        .await
        .expect("a deadline is a status, not an error");

    assert_eq!(response.status.code, 4);
    assert_eq!(response.status.code_name, "DEADLINE_EXCEEDED");
    assert_eq!(response.message_json, None);
    assert!(response.elapsed < Duration::from_secs(5));
}

#[tokio::test]
async fn binary_metadata_round_trips() {
    // Echoes the caller's custom metadata and authorization back as response headers.
    let server = scripted(Arc::new(|request, output| {
        let mut response = Response::new(pong(output));
        for (key, value) in request.metadata().clone().into_headers().iter() {
            let name = key.as_str();
            if name.starts_with("x-") || name.ends_with("-bin") || name == "authorization" {
                response
                    .metadata_mut()
                    .as_mut()
                    .insert(key.clone(), value.clone());
            }
        }
        futures::future::ready(Ok(response)).boxed()
    }))
    .await;
    let pool = fixture_pool();
    let mut call = request(
        server.address,
        "streaming.Echo",
        "Unary",
        r#"{"payload": "ping"}"#,
    );
    call.metadata = vec![metadata("trace-bin", "AAEC/w=="), metadata("x-note", "hi")];
    call.auth = Auth::Bearer {
        token: Some("token-REDACTED-example".into()),
        extra: Default::default(),
    };

    let response = call_unary(&call, &pool, &NetworkSettings::default(), None)
        .await
        .expect("the call completes");

    assert_eq!(response.status.code, 0);
    assert_eq!(find(&response.headers, "trace-bin"), Some("AAEC/w=="));
    assert_eq!(find(&response.headers, "x-note"), Some("hi"));
    assert_eq!(
        find(&response.headers, "authorization"),
        Some("Bearer token-REDACTED-example")
    );
}

#[tokio::test]
async fn rich_status_details_decoded() {
    let server = scripted(Arc::new(|_request, _output| {
        let details = ErrorDetails::with_bad_request_violation("payload", "must not be empty");
        futures::future::ready(Err(Status::with_error_details(
            Code::InvalidArgument,
            "the ping is empty",
            details,
        )))
        .boxed()
    }))
    .await;
    let pool = fixture_pool();
    let call = request(server.address, "streaming.Echo", "Unary", "{}");

    let response = call_unary(&call, &pool, &NetworkSettings::default(), None)
        .await
        .expect("an error status is a response");

    assert_eq!(response.status.code, 3);
    assert_eq!(response.status.code_name, "INVALID_ARGUMENT");
    assert_eq!(response.status.message, "the ping is empty");
    let details: serde_json::Value = serde_json::from_slice(
        response
            .status
            .details_json
            .as_deref()
            .expect("details are decoded")
            .as_bytes(),
    )
    .expect("details are JSON");
    assert_eq!(
        details[0]["@type"],
        "type.googleapis.com/google.rpc.BadRequest"
    );
    assert_eq!(details[0]["fieldViolations"][0]["field"], "payload");
    assert_eq!(
        details[0]["fieldViolations"][0]["description"],
        "must not be empty"
    );
}
