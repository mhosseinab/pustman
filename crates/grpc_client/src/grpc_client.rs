//! gRPC calls from runtime-compiled descriptors (PRD §5.6).

pub mod descriptors;
pub mod grpc_channel;
pub mod grpc_web;
pub mod message_json;
pub mod message_shape;
pub mod reflection;
// Outside `message_shape` so the `message_shape` test filter keeps its count.
#[cfg(test)]
#[path = "shape_lazy_tests.rs"]
mod shape_lazy_tests;
pub mod streaming;
#[cfg(any(test, feature = "test-support"))]
pub mod test_server;
pub mod tls_provider;
pub mod unary;
