//! A silent, unaccepting or non-gRPC server ends a load or call in a sentence that
//! names the phase and the target, well inside the injected timeouts.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use api_model::{Auth, GrpcRequest, ItemId, NetworkSettings};
use futures::future::BoxFuture;
use prost_reflect::DescriptorPool;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tonic::body::Body;
use tonic::codegen::{Service, http};
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;

use super::*;
use crate::descriptors::{DescriptorSource, load};
use crate::reflection::{ReflectionError, load_for_request_within};
use crate::unary::{GrpcError, call_unary, connect_within};

fn request(target: SocketAddr, tls: bool) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: "call".into(),
        target: target.to_string(),
        service: "helloworld.Greeter".into(),
        method: "SayHello".into(),
        message: r#"{"name":"world"}"#.into(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls,
        descriptor_source: Default::default(),
        extra: Default::default(),
    }
}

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

fn short(connect: Duration, answer: Duration, reflection: Duration) -> Timeouts {
    Timeouts {
        connect,
        answer,
        reflection,
    }
}

/// Accepts every connection and never writes a byte; the sockets stay open.
async fn silent_server() -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a local port");
    let address = listener.local_addr().expect("the bound address");
    let task = tokio::spawn(async move {
        let mut held: Vec<TcpStream> = Vec::new();
        while let Ok((stream, _peer)) = listener.accept().await {
            held.push(stream);
        }
    });
    (address, task)
}

/// Answers every request with a 404 HTML page, as a web server on the port would.
#[derive(Clone)]
struct WebPage;

impl Service<http::Request<Body>> for WebPage {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = BoxFuture<'static, Result<http::Response<Body>, Infallible>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _request: http::Request<Body>) -> Self::Future {
        let mut response = http::Response::new(Body::new(String::from(
            "<!doctype html><title>Not Found</title><h1>404</h1>",
        )));
        *response.status_mut() = http::StatusCode::NOT_FOUND;
        response.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/html; charset=utf-8"),
        );
        Box::pin(async move { Ok(response) })
    }
}

async fn web_server() -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a local port");
    let address = listener.local_addr().expect("the bound address");
    let task = tokio::spawn(async move {
        if let Err(error) = Server::builder()
            .serve_with_incoming(WebPage, TcpIncoming::from(listener))
            .await
        {
            log::error!("web test server stopped: {error}");
        }
    });
    (address, task)
}

#[tokio::test]
async fn test_reflection_against_a_silent_server_ends_in_the_answer_timeout() {
    let (address, server) = silent_server().await;
    let started = Instant::now();

    let error = load_for_request_within(
        &request(address, false),
        &NetworkSettings::default(),
        None,
        short(
            Duration::from_secs(5),
            Duration::from_millis(200),
            Duration::from_secs(5),
        ),
    )
    .await
    .expect_err("a silent server never answers");

    assert!(
        matches!(error, ReflectionError::AnswerTimeout { .. }),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "{address} accepted the connection but didn't answer the reflection request within 200 ms."
        )
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    server.abort();
}

#[tokio::test]
async fn test_reflection_ends_in_the_overall_timeout_when_it_is_the_shorter_one() {
    let (address, server) = silent_server().await;

    let error = load_for_request_within(
        &request(address, false),
        &NetworkSettings::default(),
        None,
        short(
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(150),
        ),
    )
    .await
    .expect_err("a silent server never answers");

    assert!(
        matches!(error, ReflectionError::Timeout { .. }),
        "{error:?}"
    );
    assert!(
        error.to_string().starts_with(&format!(
            "{address} didn't finish sending its service definitions within 150 ms."
        )),
        "{error}"
    );
    server.abort();
}

#[tokio::test]
async fn test_a_tls_dial_to_a_server_that_never_accepts_ends_in_the_connect_timeout() {
    // The kernel completes the TCP handshake for the backlog, so the dial hangs in TLS,
    // which the connect timeout covers too.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a local port");
    let address = listener.local_addr().expect("the bound address");
    let started = Instant::now();

    let error = load_for_request_within(
        &request(address, true),
        &NetworkSettings::default(),
        None,
        short(
            Duration::from_millis(200),
            Duration::from_secs(5),
            Duration::from_secs(5),
        ),
    )
    .await
    .expect_err("nothing answers the handshake");

    assert!(
        matches!(
            error,
            ReflectionError::Call(GrpcError::ConnectTimeout { .. })
        ),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "Couldn't connect to {address} within 200 ms. Check the host and port, or whether a firewall blocks it."
        )
    );
    assert!(started.elapsed() < Duration::from_secs(2));

    // Calls dial through the same function.
    let call = connect_within(
        &request(address, true),
        &NetworkSettings::default(),
        None,
        Duration::from_millis(100),
    )
    .await
    .expect_err("nothing answers the handshake");
    assert!(matches!(call, GrpcError::ConnectTimeout { .. }), "{call:?}");
    drop(listener);
}

#[tokio::test]
async fn test_reflection_against_a_web_server_says_it_is_not_grpc() {
    let (address, server) = web_server().await;

    let error = load_for_request_within(
        &request(address, false),
        &NetworkSettings::default(),
        None,
        short(
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_secs(5),
        ),
    )
    .await
    .expect_err("a web page is not reflection");

    assert_eq!(
        error.to_string(),
        format!(
            "{address} answered with HTTP 404 (text/html), not gRPC. Check the host and port; gRPC servers often listen on a port other than 443."
        )
    );
    server.abort();
}

#[tokio::test]
async fn test_a_unary_call_to_a_web_server_says_it_is_not_grpc() {
    let (address, server) = web_server().await;

    let error = call_unary(
        &request(address, false),
        &fixture_pool(),
        &NetworkSettings::default(),
        None,
    )
    .await
    .expect_err("a web page is not a gRPC status");

    let expected = NotGrpc {
        target: address.to_string(),
        status: 404,
        content_type: "text/html".into(),
    };
    assert!(
        matches!(&error, GrpcError::NotGrpc(not_grpc) if *not_grpc == expected),
        "{error:?}"
    );
    server.abort();
}

#[test]
fn test_durations_read_in_seconds_or_milliseconds() {
    assert_eq!(Within(Duration::from_secs(10)).to_string(), "10 s");
    assert_eq!(Within(Duration::from_millis(1500)).to_string(), "1.5 s");
    assert_eq!(Within(Duration::from_millis(200)).to_string(), "200 ms");
}
