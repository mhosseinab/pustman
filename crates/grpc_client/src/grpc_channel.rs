//! The HTTP/2 channel calls and reflection share, with the limits that keep a silent
//! server from hanging them.
//!
//! - [`Timeouts`] bound the dial (TCP plus TLS), each reflection answer and the whole
//!   reflection load. Tests shrink them; the editor takes the reflection bound from the
//!   `request.timeout_ms` setting.
//! - [`GrpcChannel`] refuses a response that is not gRPC (an HTTP status other than 200
//!   or a content type other than `application/grpc*`) before tonic decodes its body,
//!   so a web server on the port reads as [`NotGrpc`], not as a framing error.

use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use tonic::codegen::{StdError, http};
use tonic::transport::Channel;
use tower_service::Service;

/// How long each phase of reaching a gRPC server may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// The TCP connection plus the TLS handshake.
    pub connect: Duration,
    /// Each reflection answer, the first one included.
    pub answer: Duration,
    /// The whole reflection load, after the connection is up.
    pub reflection: Duration,
}

impl Timeouts {
    pub const DEFAULT_CONNECT: Duration = Duration::from_secs(10);
    pub const DEFAULT_ANSWER: Duration = Duration::from_secs(10);
    pub const DEFAULT_REFLECTION: Duration = Duration::from_secs(30);
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Self::DEFAULT_CONNECT,
            answer: Self::DEFAULT_ANSWER,
            reflection: Self::DEFAULT_REFLECTION,
        }
    }
}

/// `10 s`, or `250 ms` below a second, for error sentences.
pub struct Within(pub Duration);

impl fmt::Display for Within {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 >= Duration::from_secs(1) && self.0.subsec_millis() == 0 {
            write!(f, "{} s", self.0.as_secs())
        } else if self.0 >= Duration::from_secs(1) {
            write!(f, "{:.1} s", self.0.as_secs_f64())
        } else {
            write!(f, "{} ms", self.0.as_millis())
        }
    }
}

/// The server answered, but not as a gRPC server.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "{target} answered with HTTP {status} ({content_type}), not gRPC. Check the host and port; gRPC servers often listen on a port other than 443."
)]
pub struct NotGrpc {
    /// `host:port`.
    pub target: String,
    pub status: u16,
    /// The media type without parameters, or `no content type`.
    pub content_type: String,
}

impl NotGrpc {
    /// The [`NotGrpc`] behind a failed call's status, if that is why it failed.
    pub fn behind(error: &(dyn std::error::Error + 'static)) -> Option<NotGrpc> {
        let mut current = Some(error);
        while let Some(error) = current {
            if let Some(not_grpc) = error.downcast_ref::<NotGrpc>() {
                return Some(not_grpc.clone());
            }
            current = error.source();
        }
        None
    }

    /// `Some` when `response` is not a gRPC response. A response carrying `grpc-status`
    /// is gRPC whatever its HTTP status (tonic maps it), so it passes.
    fn check<B>(response: &http::Response<B>, target: &str) -> Option<NotGrpc> {
        if response.headers().contains_key("grpc-status") {
            return None;
        }
        let content_type = response
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase()
            })
            .filter(|value| !value.is_empty());
        let grpc_type = content_type
            .as_deref()
            .is_some_and(|value| value.starts_with("application/grpc"));
        if response.status() == http::StatusCode::OK && grpc_type {
            return None;
        }
        Some(NotGrpc {
            target: target.to_string(),
            status: response.status().as_u16(),
            content_type: content_type.unwrap_or_else(|| String::from("no content type")),
        })
    }
}

/// A tonic [`Channel`] that refuses non-gRPC responses with [`NotGrpc`].
#[derive(Clone, Debug)]
pub struct GrpcChannel {
    inner: Channel,
    target: Arc<str>,
}

impl GrpcChannel {
    /// `target` is the `host:port` errors name.
    pub fn new(inner: Channel, target: impl Into<Arc<str>>) -> Self {
        Self {
            inner,
            target: target.into(),
        }
    }

    pub fn target(&self) -> &str {
        &self.target
    }
}

impl Service<http::Request<tonic::body::Body>> for GrpcChannel {
    type Response = http::Response<tonic::body::Body>;
    type Error = StdError;
    type Future = BoxFuture<'static, Result<Self::Response, StdError>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StdError>> {
        Service::poll_ready(&mut self.inner, cx).map_err(Into::into)
    }

    fn call(&mut self, request: http::Request<tonic::body::Body>) -> Self::Future {
        let response = Service::call(&mut self.inner, request);
        let target = self.target.clone();
        async move {
            let response = response.await.map_err(StdError::from)?;
            match NotGrpc::check(&response, &target) {
                Some(not_grpc) => Err(StdError::from(not_grpc)),
                None => Ok(response),
            }
        }
        .boxed()
    }
}

#[cfg(test)]
#[path = "grpc_channel_tests.rs"]
mod tests;
