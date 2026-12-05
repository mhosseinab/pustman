use super::*;
use crate::socketio_editor::fresh_socketio_request;
use crate::websocket_editor::{fresh_websocket_request, http_shape};

#[test]
fn test_websocket_row_round_trips_its_subprotocols() {
    let mut request = fresh_websocket_request();
    request.url = "wss://echo.example/{{path}}".to_string();
    request.subprotocols = vec!["graphql-ws".to_string(), "mqtt".to_string()];
    let row = websocket_history_shape(&http_shape(&request), &request.subprotocols);
    let json = serde_json::to_value(&row).unwrap();
    let stored: HttpRequest = serde_json::from_value(json).unwrap();
    let id = ItemId::new();
    let reopened = websocket_from_history(stored, id);
    assert_eq!(reopened.id, id);
    assert_eq!(reopened.url, request.url);
    assert_eq!(reopened.subprotocols, request.subprotocols);
}

#[test]
fn test_socketio_row_round_trips_connection_fields_but_never_the_auth_payload() {
    let mut request = fresh_socketio_request();
    request.url = "https://chat.example".to_string();
    request.path = "/io".to_string();
    request.namespace = "/admin".to_string();
    request.handshake_timeout_ms = Some(2500);
    request.listen = vec!["news".to_string()];
    request.all_events = false;
    request.auth_payload = "{\"token\":\"token-REDACTED-example\"}".to_string();
    let row = socketio_history_shape(&crate::socketio_editor::http_shape(&request), &request);
    let json = serde_json::to_value(&row).unwrap();
    assert!(!json.to_string().contains("token-REDACTED-example"));
    let stored: HttpRequest = serde_json::from_value(json).unwrap();
    let reopened = socketio_from_history(stored, ItemId::new());
    assert_eq!(reopened.path, "/io");
    assert_eq!(reopened.namespace, "/admin");
    assert_eq!(reopened.handshake_timeout_ms, Some(2500));
    assert_eq!(reopened.listen, vec!["news".to_string()]);
    assert!(!reopened.all_events);
    assert!(reopened.auth_payload.is_empty());
}

#[test]
fn test_older_socketio_row_without_fields_reopens_with_defaults() {
    let stored: HttpRequest = serde_json::from_value(serde_json::json!({
        "id": ItemId::new(),
        "name": "old",
        "method": "GET",
        "url": "https://chat.example",
    }))
    .unwrap();
    let reopened = socketio_from_history(stored, ItemId::new());
    assert_eq!(reopened.path, "/socket.io");
    assert_eq!(reopened.namespace, "/");
    assert!(reopened.all_events);
}
