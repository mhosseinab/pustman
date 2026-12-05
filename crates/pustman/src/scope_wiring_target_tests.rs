//! A Socket.IO target keeps URL, path and namespace apart: no choice of text can
//! make two different requests share a target, and the URL alone is what a connection
//! grant describes.

use std::collections::BTreeMap;

use api_model::{ItemId, SocketIoRequest};

use super::RequestTarget;

fn socketio(url: &str, path: &str, namespace: &str) -> SocketIoRequest {
    SocketIoRequest {
        id: ItemId::new(),
        name: String::from("Room"),
        url: url.to_string(),
        path: path.to_string(),
        namespace: namespace.to_string(),
        headers: Vec::new(),
        auth_payload: String::new(),
        handshake_timeout_ms: None,
        listen: Vec::new(),
        all_events: true,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn test_socketio_targets_with_newlines_in_their_fields_stay_distinct() {
    let one = RequestTarget::of_socketio(&socketio("wss://a.example.test\n/b", "/c", "/"));
    let other = RequestTarget::of_socketio(&socketio("wss://a.example.test", "/b\n/c", "/"));
    assert!(one != other);
}

#[test]
fn test_a_socketio_target_url_is_the_url_alone() {
    let target = RequestTarget::of_socketio(&socketio("wss://a.example.test", "/io", "/chat"));
    assert_eq!(target.url, "wss://a.example.test");
}
