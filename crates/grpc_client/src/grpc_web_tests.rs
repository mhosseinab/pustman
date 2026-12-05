use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use api_model::{
    Auth, GrpcRequest, ItemId, KeyValue, NetworkSettings, ProxyConfig, ProxyMode, ProxyScheme,
};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use http_body_util::StreamBody;
use hyper::body::Frame;
use prost_reflect::DescriptorPool;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tonic::body::Body;
use tonic::codegen::{Bytes, Service, StdError, http};
use tonic::transport::server::TcpIncoming;
use tonic::transport::{Channel, Server};
use tonic_web::GrpcWebLayer;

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

fn request(target: String, service: &str, method: &str, message: &str) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: "call".into(),
        target,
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

fn find<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

/// The in-process test server behind tonic-web's `GrpcWebLayer`, HTTP/1.1 accepted. A request
/// carrying `x-fail` gets NOT_FOUND in a real trailer frame instead.
struct WebServer {
    address: SocketAddr,
    versions: Arc<Mutex<Vec<http::Version>>>,
    _backend: TestServer,
    task: JoinHandle<()>,
}

impl Drop for WebServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone)]
struct Gateway {
    backend: Channel,
    versions: Arc<Mutex<Vec<http::Version>>>,
}

impl Service<http::Request<Body>> for Gateway {
    type Response = http::Response<Body>;
    type Error = StdError;
    type Future = BoxFuture<'static, Result<http::Response<Body>, StdError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), StdError>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        self.versions
            .lock()
            .expect("versions lock")
            .push(request.version());
        if request.headers().contains_key("x-fail") {
            let mut trailers = http::HeaderMap::new();
            trailers.insert("grpc-status", http::HeaderValue::from_static("5"));
            trailers.insert(
                "grpc-message",
                http::HeaderValue::from_static("no such greeting"),
            );
            trailers.insert("x-trace-id", http::HeaderValue::from_static("trace-7"));
            // A stream, not an empty body: hyper ends a known-empty body before its trailers.
            let body = StreamBody::new(futures::stream::once(async move {
                Ok::<_, tonic::Status>(Frame::<Bytes>::trailers(trailers))
            }));
            let response = http::Response::builder()
                .header("content-type", "application/grpc")
                .body(Body::new(body))
                .expect("a valid response");
            return async move { Ok(response) }.boxed();
        }
        *request.version_mut() = http::Version::HTTP_2;
        let mut backend = self.backend.clone();
        async move {
            std::future::poll_fn(|cx| backend.poll_ready(cx)).await?;
            backend.call(request).await.map_err(StdError::from)
        }
        .boxed()
    }
}

async fn web_server() -> WebServer {
    let backend = TestServer::start(Reflection::Off).await.expect("backend");
    let channel = tonic::transport::Endpoint::from_shared(backend.url())
        .expect("backend url")
        .connect()
        .await
        .expect("backend connects");
    let versions = Arc::new(Mutex::new(Vec::new()));
    let gateway = Gateway {
        backend: channel,
        versions: versions.clone(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let task = tokio::spawn(async move {
        if let Err(error) = Server::builder()
            .accept_http1(true)
            .layer(GrpcWebLayer::new())
            .serve_with_incoming(gateway, TcpIncoming::from(listener))
            .await
        {
            log::error!("grpc-web test server stopped: {error}");
        }
    });
    WebServer {
        address,
        versions,
        _backend: backend,
        task,
    }
}

/// A loopback HTTP CONNECT proxy that resolves every name to loopback and counts tunnels.
async fn connect_proxy() -> (u16, Arc<AtomicUsize>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if client.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let Some(target) = head
                    .strip_prefix("CONNECT ")
                    .and_then(|rest| rest.split_whitespace().next())
                else {
                    return;
                };
                let Some(port) = target
                    .rsplit(':')
                    .next()
                    .and_then(|p| p.parse::<u16>().ok())
                else {
                    return;
                };
                seen.fetch_add(1, Ordering::SeqCst);
                let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", port)).await else {
                    return;
                };
                if client
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                tokio::io::copy_bidirectional(&mut client, &mut upstream)
                    .await
                    .ok();
            });
        }
    });
    (port, count, task)
}

#[tokio::test]
async fn grpc_web_unary_ok_over_http1() {
    let server = web_server().await;
    let response = call_unary(
        &request(
            server.address.to_string(),
            "helloworld.Greeter",
            "SayHello",
            r#"{"name":"web"}"#,
        ),
        &fixture_pool(),
        &NetworkSettings::default(),
        None,
    )
    .await
    .expect("the call reaches a status");

    assert_eq!(response.status.code_name, "OK");
    let reply: serde_json::Value =
        serde_json::from_str(response.message_json.as_deref().expect("a reply")).expect("json");
    assert_eq!(reply, serde_json::json!({"message": "Hello web"}));
    assert_eq!(
        *server.versions.lock().expect("versions lock"),
        vec![http::Version::HTTP_11]
    );
}

#[tokio::test]
async fn grpc_web_server_streaming_receives_all_messages() {
    let server = web_server().await;
    let streamed = call_server_streaming(
        &request(
            server.address.to_string(),
            "streaming.Echo",
            "ServerStream",
            r#"{"payload":"p"}"#,
        ),
        &fixture_pool(),
        &NetworkSettings::default(),
        None,
    )
    .await
    .expect("the call reaches a status");

    let messages: Vec<serde_json::Value> = streamed
        .messages
        .iter()
        .map(|message| serde_json::from_str(message).expect("json"))
        .collect();
    assert_eq!(
        messages,
        vec![
            serde_json::json!({"payload": "p-0"}),
            serde_json::json!({"payload": "p-1"}),
            serde_json::json!({"payload": "p-2"}),
        ]
    );
    assert_eq!(streamed.response.status.code_name, "OK");
}

#[tokio::test]
async fn grpc_web_error_status_and_trailers_decoded() {
    let server = web_server().await;
    let mut failing = request(
        server.address.to_string(),
        "helloworld.Greeter",
        "SayHello",
        r#"{"name":"web"}"#,
    );
    failing.metadata.push(KeyValue {
        key: "x-fail".into(),
        value: Some("yes".into()),
        description: None,
        enabled: true,
        extra: Default::default(),
    });
    let response = call_unary(&failing, &fixture_pool(), &NetworkSettings::default(), None)
        .await
        .expect("the call reaches a status");

    assert_eq!(
        response.status.code_name, "NOT_FOUND",
        "{:?}",
        response.status
    );
    assert_eq!(response.status.code, 5);
    assert_eq!(response.status.message, "no such greeting");
    assert_eq!(response.message_json, None);
    assert_eq!(find(&response.trailers, "x-trace-id"), Some("trace-7"));
}

#[tokio::test]
async fn client_streaming_on_grpc_web_is_refused_with_named_error() {
    let server = web_server().await;
    for method in ["ClientStream", "Bidi"] {
        let error = call_unary(
            &request(server.address.to_string(), "streaming.Echo", method, "{}"),
            &fixture_pool(),
            &NetworkSettings::default(),
            None,
        )
        .await
        .expect_err("gRPC-Web cannot stream from the client");
        assert!(
            matches!(&error, GrpcWebError::ClientStreamingUnsupported { method: named, .. } if named == method),
            "{error:?}"
        );
        assert!(error.to_string().contains("gRPC-Web cannot carry"));
    }
    assert!(
        server.versions.lock().expect("versions lock").is_empty(),
        "nothing was sent"
    );
}

#[tokio::test]
async fn grpc_web_goes_through_http_proxy() {
    let server = web_server().await;
    let (proxy_port, tunnels, proxy_task) = connect_proxy().await;
    let network = NetworkSettings {
        proxy: ProxyConfig {
            mode: ProxyMode::Manual {
                scheme: ProxyScheme::Http,
                host: "127.0.0.1".into(),
                port: proxy_port,
                auth_secret: None,
            },
            no_proxy: Vec::new(),
        },
        ..NetworkSettings::default()
    };
    // A `.test` name: loopback targets always skip the proxy.
    let target = format!("grpc-web.example.test:{}", server.address.port());
    let response = call_unary(
        &request(
            target,
            "helloworld.Greeter",
            "SayHello",
            r#"{"name":"proxy"}"#,
        ),
        &fixture_pool(),
        &network,
        None,
    )
    .await
    .expect("the call reaches a status");
    proxy_task.abort();

    assert_eq!(response.status.code_name, "OK", "{:?}", response.status);
    assert_eq!(tunnels.load(Ordering::SeqCst), 1);
}
