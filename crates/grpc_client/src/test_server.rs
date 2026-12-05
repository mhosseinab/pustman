//! An in-process gRPC server with no generated code: requests route by path through one
//! tower service, and messages are `DynamicMessage`s over the fixture protos.
//!
//! Behavior downstream tests can rely on:
//! - `helloworld.Greeter/SayHello` replies `message = "Hello <name>"`.
//! - `streaming.Echo/Unary` echoes `payload`.
//! - `streaming.Echo/ServerStream` sends three pongs, `<payload>-0` .. `<payload>-2`.
//! - `streaming.Echo/ClientStream` replies with the pings' payloads joined by `,`.
//! - `streaming.Echo/Bidi` echoes each ping as it arrives.
//! - Anything else is `UNIMPLEMENTED`.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::future::BoxFuture;
use futures::stream::{self, BoxStream};
use futures::{FutureExt as _, StreamExt as _};
use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, MethodDescriptor, Value};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tonic::body::Body;
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder, Streaming};
use tonic::codegen::{Service, http};
use tonic::server::{
    ClientStreamingService, Grpc, ServerStreamingService, StreamingService, UnaryService,
};
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status};

use crate::descriptors::{DescriptorError, DescriptorSource, load};

/// Which reflection service the server offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reflection {
    V1,
    V1Alpha,
    Off,
}

/// The running server; dropping it stops it.
pub struct TestServer {
    address: SocketAddr,
    task: JoinHandle<()>,
}

#[derive(Debug, thiserror::Error)]
pub enum TestServerError {
    #[error(transparent)]
    Descriptors(#[from] DescriptorError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("reflection service: {0}")]
    Reflection(String),
}

impl TestServer {
    /// Binds `127.0.0.1:0` and serves on the current tokio runtime.
    pub async fn start(reflection: Reflection) -> Result<Self, TestServerError> {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let source = DescriptorSource::ProtoFiles {
            files: vec![
                fixtures.join("protos/helloworld.proto"),
                fixtures.join("protos/streaming.proto"),
            ],
            import_paths: vec![fixtures.join("protos"), fixtures.join("include")],
        };
        let pool = load(&source)?;
        let encoded = pool.encode_to_vec();

        let reflection_service: Option<Delegate> = match reflection {
            Reflection::V1 => Some(delegate(
                "/grpc.reflection.v1.ServerReflection/",
                tonic_reflection::server::Builder::configure()
                    .register_encoded_file_descriptor_set(&encoded)
                    .build_v1()
                    .map_err(|error| TestServerError::Reflection(error.to_string()))?,
            )),
            Reflection::V1Alpha => Some(delegate(
                "/grpc.reflection.v1alpha.ServerReflection/",
                tonic_reflection::server::Builder::configure()
                    .register_encoded_file_descriptor_set(&encoded)
                    .build_v1alpha()
                    .map_err(|error| TestServerError::Reflection(error.to_string()))?,
            )),
            Reflection::Off => None,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let router = Router {
            pool,
            reflection: reflection_service,
        };
        let task = tokio::spawn(async move {
            if let Err(error) = Server::builder()
                .serve_with_incoming(router, TcpIncoming::from(listener))
                .await
            {
                log::error!("grpc test server stopped: {error}");
            }
        });
        Ok(Self { address, task })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// `http://127.0.0.1:<port>`, for `Endpoint::from_shared`.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

type HttpResponse = http::Response<Body>;
type HandlerFn = dyn Fn(http::Request<Body>) -> BoxFuture<'static, HttpResponse> + Send + Sync;

/// A path prefix and the reflection server that owns it.
#[derive(Clone)]
struct Delegate {
    prefix: &'static str,
    call: Arc<HandlerFn>,
}

fn delegate<S>(prefix: &'static str, server: S) -> Delegate
where
    S: Service<http::Request<Body>, Response = HttpResponse, Error = Infallible>
        + Clone
        + Send
        + Sync
        + 'static,
    S::Future: Send,
{
    Delegate {
        prefix,
        call: Arc::new(move |request| {
            let mut server = server.clone();
            async move {
                match server.call(request).await {
                    Ok(response) => response,
                    Err(never) => match never {},
                }
            }
            .boxed()
        }),
    }
}

#[derive(Clone)]
struct Router {
    pool: DescriptorPool,
    reflection: Option<Delegate>,
}

impl Service<http::Request<Body>> for Router {
    type Response = HttpResponse;
    type Error = Infallible;
    type Future = BoxFuture<'static, Result<HttpResponse, Infallible>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<Body>) -> Self::Future {
        let path = request.uri().path().to_string();
        if let Some(reflection) = &self.reflection
            && path.starts_with(reflection.prefix)
        {
            return (reflection.call)(request).map(Ok).boxed();
        }
        let Some(method) = find_method(&self.pool, &path) else {
            return futures::future::ready(Ok(
                Status::unimplemented(format!("no method {path}")).into_http()
            ))
            .boxed();
        };
        async move { Ok(dispatch(method, request).await) }.boxed()
    }
}

fn find_method(pool: &DescriptorPool, path: &str) -> Option<MethodDescriptor> {
    let (service, method) = path.strip_prefix('/')?.split_once('/')?;
    pool.get_service_by_name(service)?
        .methods()
        .find(|candidate| candidate.name() == method)
}

async fn dispatch(method: MethodDescriptor, request: http::Request<Body>) -> HttpResponse {
    let handler = Handler {
        method: method.clone(),
    };
    let mut grpc = Grpc::new(DynamicCodec {
        input: method.input(),
    });
    match (method.is_client_streaming(), method.is_server_streaming()) {
        (false, false) => grpc.unary(handler, request).await,
        (false, true) => grpc.server_streaming(handler, request).await,
        (true, false) => grpc.client_streaming(handler, request).await,
        (true, true) => grpc.streaming(handler, request).await,
    }
}

/// Decodes the method's input type; encodes whatever message the handler built.
struct DynamicCodec {
    input: MessageDescriptor,
}

impl Codec for DynamicCodec {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = DynamicEncoder;
    type Decoder = DynamicDecoder;

    fn encoder(&mut self) -> DynamicEncoder {
        DynamicEncoder
    }

    fn decoder(&mut self) -> DynamicDecoder {
        DynamicDecoder {
            input: self.input.clone(),
        }
    }
}

struct DynamicEncoder;

impl Encoder for DynamicEncoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn encode(&mut self, item: DynamicMessage, dst: &mut EncodeBuf<'_>) -> Result<(), Status> {
        item.encode(dst)
            .map_err(|error| Status::internal(error.to_string()))
    }
}

struct DynamicDecoder {
    input: MessageDescriptor,
}

impl Decoder for DynamicDecoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<DynamicMessage>, Status> {
        DynamicMessage::decode(self.input.clone(), src)
            .map(Some)
            .map_err(|error| Status::invalid_argument(error.to_string()))
    }
}

struct Handler {
    method: MethodDescriptor,
}

impl Handler {
    /// The reply for one request: a greeting for SayHello, else the payload echoed.
    fn reply(&self, request: &DynamicMessage, payload: String) -> DynamicMessage {
        let output = self.method.output();
        let mut reply = DynamicMessage::new(output);
        if self.method.name() == "SayHello" {
            let name = string_field(request, "name");
            reply.set_field_by_name("message", Value::String(format!("Hello {name}")));
        } else {
            reply.set_field_by_name("payload", Value::String(payload));
        }
        reply
    }
}

fn string_field(message: &DynamicMessage, name: &str) -> String {
    message
        .get_field_by_name(name)
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

type MessageStream = BoxStream<'static, Result<DynamicMessage, Status>>;

impl UnaryService<DynamicMessage> for Handler {
    type Response = DynamicMessage;
    type Future = BoxFuture<'static, Result<Response<DynamicMessage>, Status>>;

    fn call(&mut self, request: Request<DynamicMessage>) -> Self::Future {
        let message = request.into_inner();
        let reply = self.reply(&message, string_field(&message, "payload"));
        futures::future::ready(Ok(Response::new(reply))).boxed()
    }
}

impl ServerStreamingService<DynamicMessage> for Handler {
    type Response = DynamicMessage;
    type ResponseStream = MessageStream;
    type Future = BoxFuture<'static, Result<Response<MessageStream>, Status>>;

    fn call(&mut self, request: Request<DynamicMessage>) -> Self::Future {
        let message = request.into_inner();
        let payload = string_field(&message, "payload");
        let replies: Vec<Result<DynamicMessage, Status>> = (0..3)
            .map(|index| Ok(self.reply(&message, format!("{payload}-{index}"))))
            .collect();
        futures::future::ready(Ok(Response::new(stream::iter(replies).boxed()))).boxed()
    }
}

impl ClientStreamingService<DynamicMessage> for Handler {
    type Response = DynamicMessage;
    type Future = BoxFuture<'static, Result<Response<DynamicMessage>, Status>>;

    fn call(&mut self, request: Request<Streaming<DynamicMessage>>) -> Self::Future {
        let handler = Handler {
            method: self.method.clone(),
        };
        async move {
            let mut pings = request.into_inner();
            let mut payloads = Vec::new();
            let mut last = None;
            while let Some(ping) = pings.message().await? {
                payloads.push(string_field(&ping, "payload"));
                last = Some(ping);
            }
            let last = last.unwrap_or_else(|| DynamicMessage::new(handler.method.input()));
            Ok(Response::new(handler.reply(&last, payloads.join(","))))
        }
        .boxed()
    }
}

impl StreamingService<DynamicMessage> for Handler {
    type Response = DynamicMessage;
    type ResponseStream = MessageStream;
    type Future = BoxFuture<'static, Result<Response<MessageStream>, Status>>;

    fn call(&mut self, request: Request<Streaming<DynamicMessage>>) -> Self::Future {
        let handler = Arc::new(Handler {
            method: self.method.clone(),
        });
        let replies = request.into_inner().map(move |ping| {
            let ping = ping?;
            Ok(handler.reply(&ping, string_field(&ping, "payload")))
        });
        futures::future::ready(Ok(Response::new(replies.boxed()))).boxed()
    }
}
