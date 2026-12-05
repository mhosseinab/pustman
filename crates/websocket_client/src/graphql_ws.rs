//! GraphQL subscriptions over `graphql-transport-ws` (REQ-GQL-04): [`subscribe_graphql`]
//! opens a WebSocket through [`connect`] offering the `graphql-transport-ws` subprotocol,
//! sends `connection_init`, waits for `connection_ack`, subscribes once and turns the
//! protocol into [`SessionEvent`]s:
//!
//! - `connection_ack` → [`SessionEvent::Connected`], then the `subscribe` message as
//!   [`SessionEvent::Sent`];
//! - `next` → [`SessionEvent::Received`] holding the execution result JSON;
//! - `error` → [`SessionEvent::Error`] with the GraphQL error messages, then
//!   [`SessionEvent::Closed`];
//! - `complete` → [`SessionEvent::Closed`] with the reason `complete`;
//! - `ping` is answered with `pong` and not shown.
//!
//! The query variables and `connection_init` payload can hold credentials; nothing here
//! logs them or any message.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use api_model::{
    Auth, CloseReason, Message, Payload, ProtocolFields, SessionError, SessionEvent,
    SessionMessageKind, WebSocketRequest,
};
use futures::channel::{mpsc, oneshot};
use futures::{SinkExt, Stream, StreamExt};
use http_engine::TransportError;
use serde_json::{Value, json};

use crate::connect::{ConnectNetwork, SessionHandle, SessionStream, connect, now_millis};

/// The subprotocol name the server must accept.
pub const GRAPHQL_TRANSPORT_WS: &str = "graphql-transport-ws";

const EVENT_BUFFER: usize = 64;
/// The single subscription's id on the socket.
const SUBSCRIPTION_ID: &str = "1";
const COMPLETE: &str = "complete";

/// The operation to subscribe to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphqlSubscription {
    pub query: String,
    pub variables: Option<Value>,
    pub operation_name: Option<String>,
    /// The `connection_init` payload (often auth); omitted when `None`.
    pub init_payload: Option<Value>,
}

/// Stops an open subscription.
#[derive(Clone)]
pub struct GraphqlWsHandle {
    session: SessionHandle,
}

impl GraphqlWsHandle {
    /// Send `complete` for the subscription and close the socket; the stream ends with
    /// [`CloseReason::Client`].
    pub fn stop(&self) {
        send_json(
            &self.session,
            &json!({"id": SUBSCRIPTION_ID, "type": COMPLETE}),
        );
        self.session.close(1000, "");
    }
}

/// The subscription's events, in order. Dropping it closes the connection.
pub struct GraphqlWsStream {
    events: mpsc::Receiver<SessionEvent>,
    _alive: oneshot::Sender<()>,
}

impl Stream for GraphqlWsStream {
    type Item = SessionEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<SessionEvent>> {
        self.events.poll_next_unpin(cx)
    }
}

/// Open `request` (already variable-resolved) as a `graphql-transport-ws` socket and
/// subscribe to `subscription`. `ack_timeout` bounds the wait for `connection_ack`.
///
/// # Errors
///
/// A [`TransportError`] phrased for the user when the upgrade request cannot be built.
/// Later failures arrive on the stream.
pub fn subscribe_graphql(
    request: &WebSocketRequest,
    ancestors: &[&Auth],
    subscription: GraphqlSubscription,
    ack_timeout: Duration,
    network: ConnectNetwork,
) -> Result<(GraphqlWsHandle, GraphqlWsStream), TransportError> {
    let mut request = request.clone();
    request.subprotocols = vec![GRAPHQL_TRANSPORT_WS.to_string()];
    let runtime = network.runtime.clone();
    let (session, inner) = connect(&request, ancestors, network)?;
    let (events_tx, events_rx) = mpsc::channel(EVENT_BUFFER);
    let (alive_tx, alive_rx) = oneshot::channel();
    let handle = GraphqlWsHandle { session };
    runtime.spawn(run(
        inner,
        handle.session.clone(),
        subscription,
        ack_timeout,
        events_tx,
        alive_rx,
    ));
    Ok((
        handle,
        GraphqlWsStream {
            events: events_rx,
            _alive: alive_tx,
        },
    ))
}

fn text_message(text: String, kind: SessionMessageKind) -> Message {
    let bytes = text.into_bytes();
    Message {
        at: now_millis(),
        kind,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        payload: Payload::Inline(bytes),
        fields: ProtocolFields::None,
    }
}

fn send_json(session: &SessionHandle, value: &Value) {
    session.send(text_message(value.to_string(), SessionMessageKind::Text));
}

fn subscribe_message(subscription: &GraphqlSubscription) -> Value {
    let mut payload = serde_json::Map::new();
    payload.insert("query".into(), Value::String(subscription.query.clone()));
    if let Some(variables) = &subscription.variables {
        payload.insert("variables".into(), variables.clone());
    }
    if let Some(name) = &subscription.operation_name {
        payload.insert("operationName".into(), Value::String(name.clone()));
    }
    json!({"id": SUBSCRIPTION_ID, "type": "subscribe", "payload": payload})
}

/// The messages of a GraphQL `error` payload (an array of `GraphQLError`s), joined.
fn error_messages(payload: Option<&Value>) -> String {
    let messages: Vec<&str> = payload
        .and_then(Value::as_array)
        .map(|errors| {
            errors
                .iter()
                .filter_map(|error| error.get("message").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    if messages.is_empty() {
        "no message given".to_string()
    } else {
        messages.join("; ")
    }
}

fn received_text(message: &Message) -> Option<&str> {
    match (&message.payload, message.kind) {
        (Payload::Inline(bytes), SessionMessageKind::Text) => std::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

async fn finish(
    events: &mut mpsc::Sender<SessionEvent>,
    error: Option<String>,
    reason: CloseReason,
) {
    if let Some(message) = error
        && events
            .send(SessionEvent::Error(SessionError { message }))
            .await
            .is_err()
    {
        return;
    }
    // The receiver may be gone; there is nobody left to tell.
    events.send(SessionEvent::Closed { reason }).await.ok();
}

async fn run(
    mut inner: SessionStream,
    session: SessionHandle,
    subscription: GraphqlSubscription,
    ack_timeout: Duration,
    mut events: mpsc::Sender<SessionEvent>,
    mut alive: oneshot::Receiver<()>,
) {
    let mut details = None;
    let mut acknowledged = false;
    let deadline = tokio::time::sleep(ack_timeout);
    tokio::pin!(deadline);
    loop {
        let event = tokio::select! {
            // Dropping `inner` with this task closes the socket.
            _ = &mut alive => return,
            () = &mut deadline, if !acknowledged => {
                let message = format!(
                    "The GraphQL server did not acknowledge the connection (connection_ack) \
                     within {} ms. Check that it speaks graphql-transport-ws and accepts the \
                     connection_init payload.",
                    ack_timeout.as_millis()
                );
                session.close(4408, "Connection initialisation timeout");
                finish(&mut events, Some(message), CloseReason::Client).await;
                return;
            }
            event = inner.next() => event,
        };
        let forward = match event {
            None => return,
            Some(SessionEvent::Connected { details: transport }) => {
                details = Some(transport);
                let mut init = json!({"type": "connection_init"});
                if let (Some(payload), Some(object)) =
                    (&subscription.init_payload, init.as_object_mut())
                {
                    object.insert("payload".into(), payload.clone());
                }
                send_json(&session, &init);
                None
            }
            // Only the subscribe and complete messages are shown; init and pong are plumbing.
            Some(SessionEvent::Sent(message)) => received_text(&message)
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .filter(|value| {
                    matches!(
                        value.get("type").and_then(Value::as_str),
                        Some("subscribe" | COMPLETE)
                    )
                })
                .map(|_| SessionEvent::Sent(message)),
            Some(SessionEvent::Received(message)) => {
                let Some(value) = received_text(&message)
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                else {
                    continue;
                };
                match value.get("type").and_then(Value::as_str) {
                    Some("connection_ack") => {
                        acknowledged = true;
                        send_json(&session, &subscribe_message(&subscription));
                        details
                            .take()
                            .map(|details| SessionEvent::Connected { details })
                    }
                    Some("ping") => {
                        send_json(&session, &json!({"type": "pong"}));
                        None
                    }
                    Some("next") => value.get("payload").map(|payload| {
                        SessionEvent::Received(text_message(
                            payload.to_string(),
                            SessionMessageKind::Json,
                        ))
                    }),
                    Some("error") => {
                        let message = format!(
                            "The GraphQL server rejected the subscription: {}. Check the query \
                             and variables.",
                            error_messages(value.get("payload"))
                        );
                        session.close(1000, "");
                        let reason = CloseReason::Server {
                            code: None,
                            reason: "error".to_string(),
                        };
                        finish(&mut events, Some(message), reason).await;
                        return;
                    }
                    Some(COMPLETE) => {
                        session.close(1000, "");
                        let reason = CloseReason::Server {
                            code: None,
                            reason: COMPLETE.to_string(),
                        };
                        finish(&mut events, None, reason).await;
                        return;
                    }
                    _ => None,
                }
            }
            Some(other) => Some(other),
        };
        if let Some(event) = forward {
            let ended = matches!(event, SessionEvent::Closed { .. });
            if events.send(event).await.is_err() || ended {
                return;
            }
        }
    }
}

#[cfg(test)]
#[path = "graphql_ws_tests.rs"]
mod tests;
