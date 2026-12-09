//! gRPC-Web calls (`application/grpc-web+proto`) for servers behind a gRPC-Web proxy or
//! a browser-facing gateway.
//!
//! - The transport is hyper-util's client over the same connector as HTTP/2 calls (the
//!   request's proxy rules, client certificates and CA bundle), wrapped in tonic-web's
//!   `GrpcWebClientService`; messages keep the dynamic codec. TLS offers `h2` and
//!   `http/1.1` and uses what the server picks; plaintext is HTTP/1.1.
//! - The status and trailers come from the gRPC-Web trailer frame and land in the same
//!   [`GrpcResponse`] as an HTTP/2 call's.
//! - Only unary and server-streaming methods: gRPC-Web has no client-to-server stream,
//!   so client-streaming and bidirectional methods fail before anything is sent.

use std::sync::Arc;
use std::time::{Duration, Instant};

use api_model::{GrpcRequest, NetworkSettings};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::rt::TokioExecutor;
use prost_reflect::{DescriptorPool, MethodDescriptor};
use secrets::SecretStore;
use tonic::body::Body;
use tonic::codegen::{StdError, http};
use tonic::{Code, Request, Status};
use tonic_web::{GrpcWebCall, GrpcWebClientService};

use crate::message_json;
use crate::unary::{
    Connector, DynamicCodec, GrpcError, GrpcResponse, GrpcStatus, Stream, code_name, connector,
    endpoint_authority, find_method, from_status, metadata, method_path, pairs,
    status_or_transport, unary_over,
};

/// A gRPC-Web call that could not be made.
#[derive(Debug, thiserror::Error)]
pub enum GrpcWebError {
    #[error(
        "`{service}/{method}` streams messages from the client, which gRPC-Web cannot carry; \
         call it over gRPC (HTTP/2) instead."
    )]
    ClientStreamingUnsupported { service: String, method: String },
    #[error(transparent)]
    Grpc(#[from] GrpcError),
}

/// A finished server-streaming call: every message received, then the status.
#[derive(Clone, Debug, PartialEq)]
pub struct GrpcWebStreamResponse {
    /// Each message as proto3 JSON, in arrival order.
    pub messages: Vec<String>,
    /// The status, headers and trailers; `message_json` is always `None`.
    pub response: GrpcResponse,
}

type WebService = GrpcWebClientService<Client<Connector, GrpcWebCall<Body>>>;

/// Send `request` as one unary gRPC-Web call. Must run on a tokio runtime.
///
/// # Errors
///
/// [`GrpcWebError::ClientStreamingUnsupported`] for a client-streaming or bidirectional
/// method; otherwise as [`crate::unary::call_unary`].
pub async fn call_unary(
    request: &GrpcRequest,
    pool: &DescriptorPool,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
) -> Result<GrpcResponse, GrpcWebError> {
    web_method(request, pool)?;
    Ok(unary_over(request, pool, open(request, network, secrets)).await?)
}

/// Send `request` to a server-streaming method over gRPC-Web and collect the reply
/// stream. Must run on a tokio runtime.
///
/// # Errors
///
/// As [`call_unary`]. A gRPC status, OK or not, is an `Ok` response.
pub async fn call_server_streaming(
    request: &GrpcRequest,
    pool: &DescriptorPool,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
) -> Result<GrpcWebStreamResponse, GrpcWebError> {
    let started = Instant::now();
    let method = web_method(request, pool)?;
    let message =
        message_json::parse(&request.message, &method.input()).map_err(GrpcError::from)?;
    let metadata = metadata(request)?;
    let path = method_path(request)?;
    let deadline = request.deadline_ms.map(Duration::from_millis);

    let call = async {
        let mut grpc = open(request, network, secrets).await?;
        if let Err(error) = grpc.ready().await {
            return Err(GrpcError::Connect(
                Into::<StdError>::into(error).to_string(),
            ));
        }
        let mut outgoing = Request::new(message);
        *outgoing.metadata_mut() = metadata;
        if let Some(deadline) = deadline {
            outgoing.set_timeout(deadline);
        }
        let codec = DynamicCodec::new(method.output());
        let response = match grpc.server_streaming(outgoing, path, codec).await {
            Ok(response) => response,
            Err(status) => return Ok((Vec::new(), status_or_transport(&status, pool)?)),
        };
        let headers = pairs(response.metadata());
        let mut stream = response.into_inner();
        let mut messages = Vec::new();
        loop {
            match stream.message().await {
                Ok(Some(reply)) => messages.push(message_json::to_json(&reply)),
                Ok(None) => break,
                Err(status) => return Ok((messages, from_status(&status, headers, pool))),
            }
        }
        let trailers = match stream.trailers().await {
            Ok(trailers) => trailers.map(|map| pairs(&map)).unwrap_or_default(),
            Err(status) => return Ok((messages, from_status(&status, headers, pool))),
        };
        Ok((
            messages,
            GrpcResponse {
                message_json: None,
                status: GrpcStatus {
                    code_name: code_name(Code::Ok),
                    code: 0,
                    message: String::new(),
                    details_json: None,
                },
                headers,
                trailers,
                elapsed: Duration::ZERO,
            },
        ))
    };

    let (messages, mut response) = match deadline {
        Some(deadline) => match tokio::time::timeout(deadline, call).await {
            Ok(outcome) => outcome?,
            Err(_elapsed) => (
                Vec::new(),
                from_status(
                    &Status::deadline_exceeded("Deadline exceeded"),
                    Vec::new(),
                    pool,
                ),
            ),
        },
        None => call.await?,
    };
    response.elapsed = started.elapsed();
    Ok(GrpcWebStreamResponse { messages, response })
}

/// The request's method, refused when it streams from the client.
fn web_method(
    request: &GrpcRequest,
    pool: &DescriptorPool,
) -> Result<MethodDescriptor, GrpcWebError> {
    let method = find_method(request, pool)?;
    if method.is_client_streaming() {
        return Err(GrpcWebError::ClientStreamingUnsupported {
            service: request.service.clone(),
            method: request.method.clone(),
        });
    }
    Ok(method)
}

/// A gRPC-Web client for the request's target.
async fn open(
    request: &GrpcRequest,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
) -> Result<tonic::client::Grpc<WebService>, GrpcError> {
    let alpn = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let (connector, url) = connector(request, network, secrets, alpn).await?;
    // hyper-util's client wants absolute URIs. The connector dials `url` and does TLS
    // itself, so a plain `http` origin keeps hyper from expecting TLS of its own.
    let origin =
        http::Uri::try_from(format!("http://{}", endpoint_authority(&url)?)).map_err(|_error| {
            GrpcError::InvalidTarget {
                target: http_engine::url_for_display(&request.target),
            }
        })?;
    let client = Client::builder(TokioExecutor::new()).build(connector);
    Ok(tonic::client::Grpc::with_origin(
        GrpcWebClientService::new(client),
        origin,
    ))
}

impl Connection for Stream {
    fn connected(&self) -> Connected {
        match self {
            Stream::Plain(_) => Connected::new(),
            Stream::Tls(stream) => {
                if stream.get_ref().1.alpn_protocol() == Some(b"h2") {
                    Connected::new().negotiated_h2()
                } else {
                    Connected::new()
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "grpc_web_tests.rs"]
mod tests;
