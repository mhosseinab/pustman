//! The gRPC editor's transport setting: "gRPC (HTTP/2)" or "gRPC-Web".
//!
//! - It lives in the request's settings map (`GrpcRequest::extra`, key [`TRANSPORT_KEY`])
//!   so a `.grpc.json` file keeps it without a new field; HTTP/2 is the default and is
//!   saved as no key at all, so older files stay byte-identical.
//! - gRPC-Web carries unary and server-streaming calls only. A client-streaming or
//!   bidirectional method is refused before anything is sent, and [`web_refusal`] is the
//!   reason the Invoke button's tooltip and the inline error give.
//! - Descriptors still load over HTTP/2 reflection; a gRPC-Web-only proxy cannot serve
//!   reflection's bidirectional stream, so a failed load suggests `.proto` files instead.

use api_model::GrpcRequest;
use grpc_client::descriptors::MethodKind;
use serde_json::Value;

/// The settings-map key the transport is saved under.
pub const TRANSPORT_KEY: &str = "transport";
/// The saved value for gRPC-Web.
const GRPC_WEB_VALUE: &str = "grpc-web";

/// The Settings tab's transport segments, in order.
pub(crate) const HTTP2_INDEX: usize = 0;
pub(crate) const GRPC_WEB_INDEX: usize = 1;

/// The fix suggested when reflection fails while the transport is gRPC-Web.
pub const REFLECTION_OVER_WEB_FIX: &str = "Reflection runs over gRPC (HTTP/2); a gRPC-Web-only \
     proxy cannot serve it. Import the service's .proto files instead.";

/// How a gRPC call reaches the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GrpcTransport {
    /// Native gRPC over HTTP/2.
    #[default]
    Http2,
    /// gRPC-Web (`application/grpc-web+proto`) over HTTP/1.1 or HTTP/2.
    GrpcWeb,
}

impl GrpcTransport {
    /// The transport `request` is saved with; an unknown value reads as HTTP/2.
    pub fn of(request: &GrpcRequest) -> Self {
        match request.extra.get(TRANSPORT_KEY) {
            Some(Value::String(value)) if value == GRPC_WEB_VALUE => Self::GrpcWeb,
            _ => Self::Http2,
        }
    }

    /// Save `self` into `request`'s settings map.
    pub fn apply(self, request: &mut GrpcRequest) {
        match self {
            Self::Http2 => {
                request.extra.remove(TRANSPORT_KEY);
            }
            Self::GrpcWeb => {
                request.extra.insert(
                    TRANSPORT_KEY.to_string(),
                    Value::String(GRPC_WEB_VALUE.to_string()),
                );
            }
        }
    }

    /// The label on the Settings tab.
    pub fn label(self) -> &'static str {
        match self {
            Self::Http2 => "gRPC (HTTP/2)",
            Self::GrpcWeb => "gRPC-Web",
        }
    }

    pub(crate) fn index(self) -> usize {
        match self {
            Self::Http2 => HTTP2_INDEX,
            Self::GrpcWeb => GRPC_WEB_INDEX,
        }
    }

    pub(crate) fn from_index(index: usize) -> Self {
        if index == GRPC_WEB_INDEX {
            Self::GrpcWeb
        } else {
            Self::Http2
        }
    }
}

/// Why `kind` cannot be invoked over `transport`, or `None` when it can.
pub fn web_refusal(transport: GrpcTransport, kind: MethodKind) -> Option<&'static str> {
    match (transport, kind) {
        (GrpcTransport::GrpcWeb, MethodKind::ClientStreaming) => Some(
            "gRPC-Web cannot stream messages from the client, so client-streaming methods \
             are unavailable. Switch Transport to gRPC (HTTP/2) on the Settings tab.",
        ),
        (GrpcTransport::GrpcWeb, MethodKind::Bidi) => Some(
            "gRPC-Web cannot stream messages from the client, so bidirectional methods \
             are unavailable. Switch Transport to gRPC (HTTP/2) on the Settings tab.",
        ),
        _ => None,
    }
}

#[cfg(test)]
#[path = "grpc_transport_tests.rs"]
mod tests;
