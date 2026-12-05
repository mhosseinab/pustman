//! The History row of a WebSocket or Socket.IO session and the request it reopens as
//!. A session row stores the HTTP-shaped request every row stores (redacted by
//! `http_engine`'s recorder like any other), plus the connection fields that shape has
//! no column for, flattened into its `extra` map: WebSocket subprotocols; the Socket.IO
//! path, namespace, handshake timeout and listen filter. Message payloads, saved messages
//! and the Socket.IO `auth` payload are never stored — History keeps no payloads.
//!
//! An older row without those fields reopens with the defaults a fresh request has.

use std::collections::BTreeMap;

use api_model::{HttpRequest, ItemId, SocketIoRequest, WebSocketRequest};
use serde_json::Value;

const SUBPROTOCOLS: &str = "subprotocols";
const PATH: &str = "path";
const NAMESPACE: &str = "namespace";
const HANDSHAKE_TIMEOUT_MS: &str = "handshake_timeout_ms";
const LISTEN: &str = "listen";
const ALL_EVENTS: &str = "all_events";

/// The request a WebSocket session's History row records: `shape` plus its
/// `subprotocols`.
pub fn websocket_history_shape(shape: &HttpRequest, subprotocols: &[String]) -> HttpRequest {
    let mut shape = shape.clone();
    if !subprotocols.is_empty() {
        shape
            .extra
            .insert(SUBPROTOCOLS.to_string(), Value::from(subprotocols.to_vec()));
    }
    shape
}

/// The request a Socket.IO session's History row records: `shape` plus `request`'s
/// connection fields (never its `auth` payload).
pub fn socketio_history_shape(shape: &HttpRequest, request: &SocketIoRequest) -> HttpRequest {
    let mut shape = shape.clone();
    let extra = &mut shape.extra;
    extra.insert(PATH.to_string(), Value::from(request.path.clone()));
    extra.insert(
        NAMESPACE.to_string(),
        Value::from(request.namespace.clone()),
    );
    if let Some(timeout) = request.handshake_timeout_ms {
        extra.insert(HANDSHAKE_TIMEOUT_MS.to_string(), Value::from(timeout));
    }
    if !request.listen.is_empty() {
        extra.insert(LISTEN.to_string(), Value::from(request.listen.clone()));
    }
    extra.insert(ALL_EVENTS.to_string(), Value::from(request.all_events));
    shape
}

/// The WebSocket request a session row reopens as, under `id`.
pub fn websocket_from_history(mut request: HttpRequest, id: ItemId) -> WebSocketRequest {
    let subprotocols = take_strings(&mut request, SUBPROTOCOLS).unwrap_or_default();
    WebSocketRequest {
        id,
        name: request.name,
        url: request.url,
        headers: request.headers,
        params: request.params,
        subprotocols,
        auth: request.auth,
        settings: request.settings,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// The Socket.IO request a session row reopens as, under `id`.
pub fn socketio_from_history(mut request: HttpRequest, id: ItemId) -> SocketIoRequest {
    let path = match request.extra.remove(PATH) {
        Some(Value::String(path)) => path,
        _ => String::from("/socket.io"),
    };
    let namespace = match request.extra.remove(NAMESPACE) {
        Some(Value::String(namespace)) => namespace,
        _ => String::from("/"),
    };
    let handshake_timeout_ms = request
        .extra
        .remove(HANDSHAKE_TIMEOUT_MS)
        .and_then(|value| value.as_u64());
    let listen = take_strings(&mut request, LISTEN).unwrap_or_default();
    let all_events = match request.extra.remove(ALL_EVENTS) {
        Some(Value::Bool(all_events)) => all_events,
        _ => true,
    };
    SocketIoRequest {
        id,
        name: request.name,
        url: request.url,
        path,
        namespace,
        headers: request.headers,
        auth_payload: String::new(),
        handshake_timeout_ms,
        listen,
        all_events,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn take_strings(request: &mut HttpRequest, key: &str) -> Option<Vec<String>> {
    match request.extra.remove(key)? {
        Value::Array(values) => Some(
            values
                .into_iter()
                .filter_map(|value| match value {
                    Value::String(text) => Some(text),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

#[cfg(test)]
#[path = "session_history_tests.rs"]
mod tests;
