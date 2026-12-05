//! Raw WebSocket and Socket.IO sessions (PRD §5.4–5.5).

pub mod connect;
pub mod connection_settings;
pub mod frames;
pub mod graphql_ws;
pub mod handshake;
pub mod socketio;
pub mod socketio_emit;
#[cfg(any(test, feature = "test-support"))]
pub mod socketio_test_server_legacy;
pub mod socketio_version;
#[cfg(any(test, feature = "test-support"))]
pub mod test_echo_server;
#[cfg(any(test, feature = "test-support"))]
pub mod test_socketio_server;
pub mod tls_provider;
