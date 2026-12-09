//! Unary calls (REQ-GRPC-04/05): metadata (ASCII and `-bin`), auth as metadata, a
//! deadline, TLS or plaintext h2c, client certificates and the CA bundle.
//!
//! - The connection goes through `http_engine::session_network`: the same proxy rules,
//!   client-certificate lookup and CA loading as every other protocol, with ALPN `h2`.
//! - A gRPC status, OK or not, is a [`GrpcResponse`]; [`GrpcError`] is for calls that
//!   never reached a status (bad target, unknown method, invalid message, no connection).
//! - Metadata values are never logged or quoted in errors: auth and `{{secret}}`
//!   variables end up there.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use api_model::{Auth, GrpcRequest, NetworkSettings};
use base64::Engine as _;
use base64::alphabet;
use base64::engine::general_purpose::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use http_engine::{SendSettings, TransportError};
use hyper_util::rt::TokioIo;
use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, MethodDescriptor};
use secrets::SecretStore;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tonic::client::GrpcService;
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::codegen::{Body, Bytes, StdError, http};
use tonic::metadata::{
    AsciiMetadataValue, BinaryMetadataKey, BinaryMetadataValue, KeyAndValueRef, MetadataKey,
    MetadataMap,
};
use tonic::transport::Endpoint;
use tonic::{Code, Request, Status};
use tower_service::Service;
use url::Url;

use crate::grpc_channel::{GrpcChannel, NotGrpc, Timeouts, Within};
use crate::message_json::{self, MessageError};
use crate::tls_provider::ensure_crypto_provider;

/// The outcome of a call that reached a gRPC status.
#[derive(Clone, Debug, PartialEq)]
pub struct GrpcResponse {
    /// The reply as proto3 JSON; `None` when the status is not OK.
    pub message_json: Option<String>,
    pub status: GrpcStatus,
    /// Response headers; `-bin` values base64-encoded.
    pub headers: Vec<(String, String)>,
    /// Response trailers; `-bin` values base64-encoded.
    pub trailers: Vec<(String, String)>,
    pub elapsed: Duration,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GrpcStatus {
    /// `OK`, `DEADLINE_EXCEEDED`, …
    pub code_name: &'static str,
    pub code: i32,
    pub message: String,
    /// The `google.rpc.Status` details as a JSON array, each entry with its `@type`.
    pub details_json: Option<String>,
}

/// A call that never reached a status.
#[derive(Debug, thiserror::Error)]
pub enum GrpcError {
    #[error("`{target}` is not a valid gRPC target; use host:port or a URL.")]
    InvalidTarget { target: String },
    #[error("The method `{service}/{method}` is not in the loaded descriptors.")]
    UnknownMethod { service: String, method: String },
    #[error("The request message is invalid: {0}")]
    Message(#[from] MessageError),
    #[error("Metadata `{key}`: {reason}.")]
    Metadata { key: String, reason: &'static str },
    #[error("This auth type cannot be sent over gRPC; use Bearer, Basic or API key.")]
    UnsupportedAuth,
    #[error("{}", .0.user_message())]
    Transport(TransportError),
    #[error("Could not connect: {0}")]
    Connect(String),
    #[error(
        "Couldn't connect to {target} within {}. Check the host and port, or whether a firewall blocks it.",
        Within(*after)
    )]
    ConnectTimeout { target: String, after: Duration },
    #[error(transparent)]
    NotGrpc(#[from] NotGrpc),
}

/// Send `request` as one unary call. Must run on a tokio runtime.
///
/// # Errors
///
/// [`GrpcError`] when the call could not be made at all; every gRPC status, including a
/// missed deadline, is an `Ok` [`GrpcResponse`].
pub async fn call_unary(
    request: &GrpcRequest,
    pool: &DescriptorPool,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
) -> Result<GrpcResponse, GrpcError> {
    let open = async {
        connect(request, network, secrets)
            .await
            .map(tonic::client::Grpc::new)
    };
    unary_over(request, pool, open).await
}

/// One unary call over the client `open` yields: the HTTP/2 channel, or gRPC-Web.
pub(crate) async fn unary_over<T>(
    request: &GrpcRequest,
    pool: &DescriptorPool,
    open: impl Future<Output = Result<tonic::client::Grpc<T>, GrpcError>>,
) -> Result<GrpcResponse, GrpcError>
where
    T: GrpcService<tonic::body::Body>,
    T::ResponseBody: Body<Data = Bytes> + Send + 'static,
    <T::ResponseBody as Body>::Error: Into<StdError>,
{
    let started = Instant::now();
    let method = find_method(request, pool)?;
    let message = message_json::parse(&request.message, &method.input())?;
    let metadata = metadata(request)?;
    let path = method_path(request)?;
    let deadline = request.deadline_ms.map(Duration::from_millis);

    let call = async {
        let mut outgoing = Request::new(message);
        *outgoing.metadata_mut() = metadata;
        if let Some(deadline) = deadline {
            outgoing.set_timeout(deadline);
        }
        let mut grpc = open.await?;
        if let Err(error) = grpc.ready().await {
            return Err(GrpcError::Connect(
                Into::<StdError>::into(error).to_string(),
            ));
        }
        // Server-streaming with one request message is a unary call on the wire, and
        // keeps headers and trailers apart (tonic's `unary` merges them).
        let codec = DynamicCodec::new(method.output());
        let response = match grpc.server_streaming(outgoing, path, codec).await {
            Ok(response) => response,
            Err(status) => return status_or_transport(&status, pool),
        };
        let headers = pairs(response.metadata());
        let mut stream = response.into_inner();
        let reply = match stream.message().await {
            Ok(reply) => reply,
            Err(status) => return Ok(from_status(&status, headers, pool)),
        };
        let trailers = match stream.trailers().await {
            Ok(trailers) => trailers.map(|map| pairs(&map)).unwrap_or_default(),
            Err(status) => return Ok(from_status(&status, headers, pool)),
        };
        Ok(GrpcResponse {
            message_json: reply.as_ref().map(message_json::to_json),
            status: GrpcStatus {
                code_name: code_name(Code::Ok),
                code: 0,
                message: String::new(),
                details_json: None,
            },
            headers,
            trailers,
            elapsed: Duration::ZERO,
        })
    };

    let outcome = match deadline {
        Some(deadline) => match tokio::time::timeout(deadline, call).await {
            Ok(outcome) => outcome,
            Err(_elapsed) => Ok(from_status(
                &Status::deadline_exceeded("Deadline exceeded"),
                Vec::new(),
                pool,
            )),
        },
        None => call.await,
    };
    outcome.map(|mut response| {
        response.elapsed = started.elapsed();
        // A server enforcing the same `grpc-timeout` resets the stream, which the client
        // sees as CANCELLED; past the deadline, the caller's view is DEADLINE_EXCEEDED.
        if response.status.code == i32::from(Code::Cancelled)
            && deadline.is_some_and(|deadline| response.elapsed >= deadline)
        {
            response.status.code = i32::from(Code::DeadlineExceeded);
            response.status.code_name = code_name(Code::DeadlineExceeded);
        }
        response
    })
}

/// The request's method in the loaded descriptors.
pub(crate) fn find_method(
    request: &GrpcRequest,
    pool: &DescriptorPool,
) -> Result<MethodDescriptor, GrpcError> {
    pool.get_service_by_name(&request.service)
        .and_then(|service| {
            service
                .methods()
                .find(|candidate| candidate.name() == request.method)
        })
        .ok_or_else(|| GrpcError::UnknownMethod {
            service: request.service.clone(),
            method: request.method.clone(),
        })
}

/// `/<service>/<method>`, the call's HTTP/2 path.
pub(crate) fn method_path(request: &GrpcRequest) -> Result<http::uri::PathAndQuery, GrpcError> {
    http::uri::PathAndQuery::try_from(format!("/{}/{}", request.service, request.method)).map_err(
        |_error| GrpcError::UnknownMethod {
            service: request.service.clone(),
            method: request.method.clone(),
        },
    )
}

/// A channel to the request's target through the shared network rules, given
/// [`Timeouts::DEFAULT_CONNECT`] to come up.
pub async fn connect(
    request: &GrpcRequest,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
) -> Result<GrpcChannel, GrpcError> {
    connect_within(request, network, secrets, Timeouts::DEFAULT_CONNECT).await
}

/// [`connect`], giving the TCP connection plus the TLS handshake `connect_timeout`.
pub async fn connect_within(
    request: &GrpcRequest,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
    connect_timeout: Duration,
) -> Result<GrpcChannel, GrpcError> {
    let (mut connector, url) = connector(request, network, secrets, vec![b"h2".to_vec()]).await?;
    connector.connect_timeout = connect_timeout;
    // tonic refuses an `https` URI without its own TLS; the connector does TLS itself.
    let authority = endpoint_authority(&url)?;
    let endpoint = Endpoint::from_shared(format!("http://{authority}")).map_err(|_error| {
        GrpcError::InvalidTarget {
            target: http_engine::url_for_display(&request.target),
        }
    })?;
    let timed_out = || GrpcError::ConnectTimeout {
        target: authority.clone(),
        after: connect_timeout,
    };
    // The connector bounds TCP and TLS itself; this also bounds the HTTP/2 handshake.
    let channel = tokio::time::timeout(connect_timeout, endpoint.connect_with_connector(connector))
        .await
        .map_err(|_elapsed| timed_out())?
        .map_err(|error| match connect_error(error) {
            GrpcError::Transport(TransportError::Timeout { .. }) => timed_out(),
            other => other,
        })?;
    Ok(GrpcChannel::new(channel, authority))
}

/// A connector to the request's target through the shared network rules, offering
/// `alpn` over TLS, and the target URL.
pub(crate) async fn connector(
    request: &GrpcRequest,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
    alpn: Vec<Vec<u8>>,
) -> Result<(Connector, Url), GrpcError> {
    let (url, tls) = target_url(request)?;
    let settings = SendSettings {
        network: network.clone(),
        ..SendSettings::default()
    };
    let tls_config = if tls {
        ensure_crypto_provider();
        let shared = http_engine::session_network::tls_config(&settings, &url, secrets.clone())
            .await
            .map_err(GrpcError::Transport)?;
        let mut config = (*shared).clone();
        config.alpn_protocols = alpn;
        Some(Arc::new(config))
    } else {
        None
    };
    let connector = Connector {
        settings: Arc::new(settings),
        url: url.clone(),
        tls: tls_config,
        secrets,
        connect_timeout: Timeouts::DEFAULT_CONNECT,
    };
    Ok((connector, url))
}

/// The server URL (`http`/`https`) and whether TLS is on. A scheme in the target wins
/// over the request's TLS switch.
pub fn target_url(request: &GrpcRequest) -> Result<(Url, bool), GrpcError> {
    let invalid = || GrpcError::InvalidTarget {
        target: http_engine::url_for_display(&request.target),
    };
    let target = request.target.trim();
    let (scheme, rest) = match target.split_once("://") {
        Some(("https" | "grpcs", rest)) => ("https", rest),
        Some(("http" | "grpc", rest)) => ("http", rest),
        Some(_) => return Err(invalid()),
        None if request.tls => ("https", target),
        None => ("http", target),
    };
    let url = Url::parse(&format!("{scheme}://{rest}")).map_err(|_error| invalid())?;
    if url.host_str().is_none() {
        return Err(invalid());
    }
    Ok((url, scheme == "https"))
}

pub fn endpoint_authority(url: &Url) -> Result<String, GrpcError> {
    let host = url.host_str().ok_or_else(|| GrpcError::InvalidTarget {
        target: http_engine::url_for_display(url.as_str()),
    })?;
    let port = url.port_or_known_default().unwrap_or(443);
    Ok(format!("{host}:{port}"))
}

/// A failed call's status, or the [`TransportError`] behind it when the call never
/// reached the server (a lazily dialled connection failed).
pub(crate) fn status_or_transport(
    status: &Status,
    pool: &DescriptorPool,
) -> Result<GrpcResponse, GrpcError> {
    if let Some(not_grpc) = NotGrpc::behind(status) {
        return Err(GrpcError::NotGrpc(not_grpc));
    }
    let mut source = std::error::Error::source(status);
    while let Some(current) = source {
        if let Some(transport) = current.downcast_ref::<TransportError>() {
            return Err(GrpcError::Transport(transport.clone()));
        }
        source = current.source();
    }
    Ok(from_status(status, Vec::new(), pool))
}

/// The tonic connect error, with the `TransportError` that caused it when there is one.
fn connect_error(error: tonic::transport::Error) -> GrpcError {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&error);
    while let Some(current) = source {
        if let Some(transport) = current.downcast_ref::<TransportError>() {
            return GrpcError::Transport(transport.clone());
        }
        source = current.source();
    }
    GrpcError::Connect(error.to_string())
}

/// gRPC accepts `-bin` values with or without padding.
const BINARY_VALUE: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// The request's enabled metadata plus its auth.
pub fn metadata(request: &GrpcRequest) -> Result<MetadataMap, GrpcError> {
    let mut map = MetadataMap::new();
    for entry in request.metadata.iter().filter(|entry| entry.enabled) {
        let key = entry.key.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        insert(&mut map, &key, entry.value.as_deref().unwrap_or_default())?;
    }
    match &request.auth {
        Auth::Inherit | Auth::None => {}
        Auth::Bearer { token, .. } => {
            let token = token.as_deref().unwrap_or_default();
            insert(&mut map, "authorization", &format!("Bearer {token}"))?;
        }
        Auth::Basic {
            username, password, ..
        } => {
            let credentials = format!(
                "{}:{}",
                username.as_deref().unwrap_or_default(),
                password.as_deref().unwrap_or_default()
            );
            let encoded = STANDARD.encode(credentials);
            insert(&mut map, "authorization", &format!("Basic {encoded}"))?;
        }
        // gRPC has no query string: an API key is metadata wherever it was configured.
        Auth::ApiKey { key, value, .. } => {
            let key = key
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if !key.is_empty() {
                insert(&mut map, &key, value.as_deref().unwrap_or_default())?;
            }
        }
        Auth::Digest(_)
        | Auth::OAuth2(_)
        | Auth::AwsSigV4(_)
        | Auth::JwtBearer(_)
        | Auth::OAuth1(_)
        | Auth::Unsupported(_) => return Err(GrpcError::UnsupportedAuth),
    }
    Ok(map)
}

/// Add one entry. Errors name the key, never the value.
fn insert(map: &mut MetadataMap, key: &str, value: &str) -> Result<(), GrpcError> {
    let failure = |reason| GrpcError::Metadata {
        key: key.to_string(),
        reason,
    };
    if key.ends_with("-bin") {
        let key = BinaryMetadataKey::from_bytes(key.as_bytes())
            .map_err(|_error| failure("not a valid metadata key"))?;
        let bytes = BINARY_VALUE
            .decode(value.trim())
            .map_err(|_error| failure("a -bin value must be base64"))?;
        map.append_bin(key, BinaryMetadataValue::from_bytes(&bytes));
    } else {
        let key = MetadataKey::from_bytes(key.as_bytes())
            .map_err(|_error| failure("not a valid metadata key"))?;
        let value = AsciiMetadataValue::try_from(value)
            .map_err(|_error| failure("the value must be printable ASCII"))?;
        map.append(key, value);
    }
    Ok(())
}

/// Metadata as text pairs, in wire order; `-bin` values base64-encoded.
pub(crate) fn pairs(map: &MetadataMap) -> Vec<(String, String)> {
    map.iter()
        .map(|entry| match entry {
            KeyAndValueRef::Ascii(key, value) => (
                key.as_str().to_string(),
                String::from_utf8_lossy(value.as_encoded_bytes()).into_owned(),
            ),
            KeyAndValueRef::Binary(key, value) => {
                let text = match value.to_bytes() {
                    Ok(bytes) => STANDARD.encode(bytes),
                    Err(_invalid) => String::from_utf8_lossy(value.as_encoded_bytes()).into_owned(),
                };
                (key.as_str().to_string(), text)
            }
        })
        .collect()
}

pub(crate) fn from_status(
    status: &Status,
    headers: Vec<(String, String)>,
    pool: &DescriptorPool,
) -> GrpcResponse {
    let code = status.code();
    GrpcResponse {
        message_json: None,
        status: GrpcStatus {
            code_name: code_name(code),
            code: i32::from(code),
            message: status.message().to_string(),
            details_json: details_json(status, pool),
        },
        headers,
        // A status arrives in the trailers (or a trailers-only response).
        trailers: pairs(status.metadata()),
        elapsed: Duration::ZERO,
    }
}

/// The `google.rpc.Status` details as JSON. Types come from the request's own
/// descriptors first, then the standard `google.rpc` set; an unknown type keeps its
/// bytes as base64.
fn details_json(status: &Status, pool: &DescriptorPool) -> Option<String> {
    if status.details().is_empty() {
        return None;
    }
    let decoded = match tonic_types::pb::Status::decode(status.details()) {
        Ok(decoded) => decoded,
        Err(error) => {
            log::debug!("gRPC status details are not a google.rpc.Status: {error}");
            return None;
        }
    };
    let details: Vec<serde_json::Value> = decoded
        .details
        .iter()
        .map(|any| {
            let name = any.type_url.rsplit('/').next().unwrap_or_default();
            let descriptor = pool
                .get_message_by_name(name)
                .or_else(|| rpc_pool().and_then(|rpc| rpc.get_message_by_name(name)));
            let fields = descriptor
                .and_then(|descriptor| {
                    DynamicMessage::decode(descriptor, any.value.as_slice()).ok()
                })
                .and_then(|message| serde_json::to_value(&message).ok());
            match fields {
                Some(serde_json::Value::Object(mut object)) => {
                    object.insert("@type".into(), any.type_url.clone().into());
                    serde_json::Value::Object(object)
                }
                _ => serde_json::json!({
                    "@type": any.type_url,
                    "value": STANDARD.encode(&any.value),
                }),
            }
        })
        .collect();
    serde_json::to_string_pretty(&details).ok()
}

/// The `google.rpc` error detail types tonic-types ships.
fn rpc_pool() -> Option<&'static DescriptorPool> {
    static POOL: OnceLock<Option<DescriptorPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let mut pool = DescriptorPool::global();
        match pool.decode_file_descriptor_set(tonic_types::pb::FILE_DESCRIPTOR_SET) {
            Ok(()) => Some(pool),
            Err(error) => {
                log::error!("the google.rpc descriptors did not load: {error}");
                None
            }
        }
    })
    .as_ref()
}

pub(crate) fn code_name(code: Code) -> &'static str {
    match code {
        Code::Ok => "OK",
        Code::Cancelled => "CANCELLED",
        Code::Unknown => "UNKNOWN",
        Code::InvalidArgument => "INVALID_ARGUMENT",
        Code::DeadlineExceeded => "DEADLINE_EXCEEDED",
        Code::NotFound => "NOT_FOUND",
        Code::AlreadyExists => "ALREADY_EXISTS",
        Code::PermissionDenied => "PERMISSION_DENIED",
        Code::ResourceExhausted => "RESOURCE_EXHAUSTED",
        Code::FailedPrecondition => "FAILED_PRECONDITION",
        Code::Aborted => "ABORTED",
        Code::OutOfRange => "OUT_OF_RANGE",
        Code::Unimplemented => "UNIMPLEMENTED",
        Code::Internal => "INTERNAL",
        Code::Unavailable => "UNAVAILABLE",
        Code::DataLoss => "DATA_LOSS",
        Code::Unauthenticated => "UNAUTHENTICATED",
    }
}

/// Encodes any dynamic message; decodes the given type. The client decodes the method's
/// output, a server its input.
pub(crate) struct DynamicCodec {
    decode: MessageDescriptor,
}

impl DynamicCodec {
    pub(crate) fn new(decode: MessageDescriptor) -> Self {
        Self { decode }
    }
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
            descriptor: self.decode.clone(),
        }
    }
}

pub(crate) struct DynamicEncoder;

impl Encoder for DynamicEncoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn encode(&mut self, item: DynamicMessage, dst: &mut EncodeBuf<'_>) -> Result<(), Status> {
        item.encode(dst)
            .map_err(|error| Status::internal(error.to_string()))
    }
}

pub(crate) struct DynamicDecoder {
    descriptor: MessageDescriptor,
}

impl Decoder for DynamicDecoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<DynamicMessage>, Status> {
        DynamicMessage::decode(self.descriptor.clone(), src)
            .map(Some)
            .map_err(|error| Status::internal(format!("the reply did not decode: {error}")))
    }
}

/// Dials through the shared network rules, then TLS when configured.
#[derive(Clone)]
pub(crate) struct Connector {
    settings: Arc<SendSettings>,
    url: Url,
    tls: Option<Arc<rustls::ClientConfig>>,
    secrets: Option<Arc<dyn SecretStore>>,
    /// Bounds the TCP connection plus the TLS handshake; past it the dial fails with
    /// [`TransportError::Timeout`].
    pub(crate) connect_timeout: Duration,
}

impl Service<http::Uri> for Connector {
    type Response = TokioIo<Stream>;
    type Error = TransportError;
    type Future = BoxFuture<'static, Result<TokioIo<Stream>, TransportError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), TransportError>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _uri: http::Uri) -> Self::Future {
        let this = self.clone();
        let connect_timeout = self.connect_timeout;
        let dial = async move {
            let tcp =
                http_engine::session_network::dial(&this.settings, &this.url, this.secrets).await?;
            let Some(config) = this.tls else {
                return Ok(TokioIo::new(Stream::Plain(tcp)));
            };
            let host = this.url.host_str().unwrap_or_default().to_string();
            let name = rustls::pki_types::ServerName::try_from(host).map_err(|_error| {
                TransportError::InvalidUrl {
                    url: http_engine::url_for_display(this.url.as_str()),
                }
            })?;
            let tls = tokio_rustls::TlsConnector::from(config)
                .connect(name, tcp)
                .await
                .map_err(|error| TransportError::Tls {
                    reason: format!("The TLS handshake failed: {error}"),
                })?;
            Ok(TokioIo::new(Stream::Tls(Box::new(tls))))
        };
        async move {
            tokio::time::timeout(connect_timeout, dial)
                .await
                .map_err(|_elapsed| TransportError::Timeout {
                    after: connect_timeout,
                })?
        }
        .boxed()
    }
}

/// A plaintext (h2c) or TLS connection.
pub(crate) enum Stream {
    Plain(tokio::net::TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>),
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            Stream::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            Stream::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Stream::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Stream::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

#[cfg(test)]
#[path = "unary_tests.rs"]
mod tests;
