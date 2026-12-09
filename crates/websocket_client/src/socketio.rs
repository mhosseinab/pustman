//! Socket.IO sessions (REQ-SIO-01, REQ-SIO-04): [`connect_socketio`] opens the
//! Engine.IO WebSocket transport through [`connect`] (so headers, proxy, TLS and the
//! handshake timeout follow the raw WebSocket path), connects to the namespace with the auth
//! payload, answers Engine.IO pings and turns the lifecycle into system rows:
//!
//! - `connect` → [`SessionEvent::Connected`] once the namespace accepted the socket;
//! - `connect_error` → [`SessionEvent::Error`] with the server's message, then
//!   [`SessionEvent::Closed`];
//! - `disconnect` → [`SessionEvent::Closed`] with the Socket.IO reason
//!   (`io server disconnect`, `io client disconnect`, `transport close`, …).
//!
//! V2 and V3 servers are reached through [`connect_socketio_version`]; what differs per
//! revision is in [`crate::socketio_version`].
//!
//! The protocol is spoken here rather than through a client crate: the available ones bring
//! their own TLS stack and HTTP client, which would bypass the session proxy and
//! certificate settings. Only the WebSocket transport is used (no long-polling upgrade).
//! The auth payload can hold credentials; nothing here logs it or any packet.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use api_model::{
    Auth, CloseReason, Message, Payload, ProtocolFields, SessionError, SessionEvent,
    SessionMessageKind, SocketIoRequest, WebSocketRequest,
};
use futures::channel::{mpsc, oneshot};
use futures::{SinkExt, Stream, StreamExt};
use http_engine::TransportError;

use crate::connect::{ConnectNetwork, SessionHandle, SessionStream, connect, now_millis};
use crate::socketio_version::{Heartbeat, SocketIoVersion};

const EVENT_BUFFER: usize = 64;

/// The Socket.IO disconnect reasons the log shows (the names the JavaScript client uses).
const SERVER_DISCONNECT: &str = "io server disconnect";
const CLIENT_DISCONNECT: &str = "io client disconnect";
const TRANSPORT_CLOSE: &str = "transport close";

/// Disconnects an open Socket.IO session and sends raw packets on it.
#[derive(Clone)]
pub struct SocketIoHandle {
    pub(crate) session: SocketIoSession,
    namespace: String,
}

/// The transport handle, framing binary messages for the session's Engine.IO revision.
#[derive(Clone)]
pub(crate) struct SocketIoSession {
    inner: SessionHandle,
    version: SocketIoVersion,
}

impl SocketIoSession {
    pub(crate) fn send(&self, mut message: Message) {
        let prefix = self.version.binary_frame_prefix();
        if message.kind == SessionMessageKind::Binary
            && !prefix.is_empty()
            && let Payload::Inline(bytes) = &mut message.payload
        {
            bytes.splice(0..0, prefix.iter().copied());
            message.size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        }
        self.inner.send(message);
    }

    pub(crate) fn close(&self, code: u16, reason: impl Into<String>) {
        self.inner.close(code, reason);
    }
}

impl SocketIoHandle {
    /// The namespace this session connected to, with its leading `/`.
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Leave the namespace and close the transport; the stream ends with
    /// [`CloseReason::Client`] (Socket.IO's `io client disconnect`).
    pub fn disconnect(&self) {
        self.send_packet(socket_packet('1', &self.namespace, ""));
        self.session.close(1000, CLIENT_DISCONNECT);
    }

    /// Queue one Engine.IO text packet (already encoded) on the transport.
    pub(crate) fn send_packet(&self, packet: String) {
        let bytes = packet.into_bytes();
        self.session.send(Message {
            at: now_millis(),
            kind: SessionMessageKind::Text,
            size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            payload: Payload::Inline(bytes),
            fields: ProtocolFields::None,
        });
    }
}

/// The session's events, in order. Dropping it closes the connection.
pub struct SocketIoStream {
    events: mpsc::Receiver<SessionEvent>,
    _alive: oneshot::Sender<()>,
}

impl Stream for SocketIoStream {
    type Item = SessionEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<SessionEvent>> {
        self.events.poll_next_unpin(cx)
    }
}

/// Open the Socket.IO session `request` describes. Its fields must already be
/// variable-resolved. `handshake_timeout_ms`, when set, bounds both the transport handshake
/// and the namespace connect; otherwise the send settings' timeout does.
///
/// # Errors
///
/// A [`TransportError`] phrased for the user when the session cannot start: a URL that is
/// not `http(s)`/`ws(s)`, an auth payload that is not a JSON object, or an invalid header.
/// Later failures arrive on the stream.
pub fn connect_socketio(
    request: &SocketIoRequest,
    network: ConnectNetwork,
) -> Result<(SocketIoHandle, SocketIoStream), TransportError> {
    connect_socketio_version(request, SocketIoVersion::default(), network)
}

/// [`connect_socketio`] for a chosen protocol revision.
///
/// # Errors
///
/// As [`connect_socketio`], plus an auth payload on V2/V3, which cannot carry one
/// ([`SocketIoVersion::check_auth`]).
pub fn connect_socketio_version(
    request: &SocketIoRequest,
    version: SocketIoVersion,
    mut network: ConnectNetwork,
) -> Result<(SocketIoHandle, SocketIoStream), TransportError> {
    let namespace = normalize_namespace(&request.namespace);
    let auth = auth_payload(&request.auth_payload)?;
    version.check_auth(&auth)?;
    let transport = transport_request(request, version)?;
    if let Some(timeout) = request.handshake_timeout_ms {
        network.settings.timeout = Duration::from_millis(timeout);
    }
    let timeout = network.settings.timeout;
    let runtime = network.runtime.clone();
    let (session, inner) = connect(&transport, &[], network)?;
    let (events_tx, events_rx) = mpsc::channel(EVENT_BUFFER);
    let (alive_tx, alive_rx) = oneshot::channel();
    let handle = SocketIoHandle {
        session: SocketIoSession {
            inner: session,
            version,
        },
        namespace: namespace.clone(),
    };
    let connect_packet = version
        .sends_connect(&namespace)
        .then(|| socket_packet('0', &namespace, &auth));
    runtime.spawn(run(
        inner,
        handle.clone(),
        version,
        connect_packet,
        timeout,
        events_tx,
        alive_rx,
    ));
    Ok((
        handle,
        SocketIoStream {
            events: events_rx,
            _alive: alive_tx,
        },
    ))
}

fn normalize_namespace(namespace: &str) -> String {
    let namespace = namespace.trim();
    if namespace.starts_with('/') {
        namespace.to_string()
    } else {
        format!("/{namespace}")
    }
}

/// The auth payload as compact JSON, or empty when none was typed.
fn auth_payload(text: &str) -> Result<String, TransportError> {
    if text.trim().is_empty() {
        return Ok(String::new());
    }
    // The payload can hold a token: the error never quotes it.
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(value @ serde_json::Value::Object(_)) => Ok(value.to_string()),
        _ => Err(TransportError::Protocol {
            detail: "The Socket.IO auth payload must be a JSON object, like {\"token\": \"…\"}."
                .to_string(),
        }),
    }
}

/// The Engine.IO WebSocket transport URL: `ws(s)://host/<path>/?EIO=<3|4>&transport=websocket`.
fn transport_request(
    request: &SocketIoRequest,
    version: SocketIoVersion,
) -> Result<WebSocketRequest, TransportError> {
    let invalid = || TransportError::InvalidUrl {
        url: http_engine::url_for_display(&request.url),
    };
    let mut url = url::Url::parse(request.url.trim()).map_err(|_| invalid())?;
    let scheme = match url.scheme() {
        "http" | "ws" => "ws",
        "https" | "wss" => "wss",
        _ => return Err(invalid()),
    };
    url.set_scheme(scheme).map_err(|_| invalid())?;
    let path = request.path.trim().trim_matches('/');
    let path = if path.is_empty() { "socket.io" } else { path };
    url.set_path(&format!("/{path}/"));
    url.query_pairs_mut()
        .append_pair("EIO", version.engine_io())
        .append_pair("transport", "websocket");
    Ok(WebSocketRequest {
        id: request.id,
        name: request.name.clone(),
        url: url.into(),
        headers: request.headers.clone(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: Default::default(),
    })
}

/// An Engine.IO `message` carrying a Socket.IO packet of `kind` for `namespace`.
pub(crate) fn socket_packet(kind: char, namespace: &str, data: &str) -> String {
    if namespace == "/" {
        format!("4{kind}{data}")
    } else {
        format!("4{kind}{namespace},{data}")
    }
}

/// A decoded Socket.IO packet (the part after the Engine.IO `4`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Packet<'a> {
    pub kind: u8,
    pub namespace: &'a str,
    pub ack_id: Option<u64>,
    pub data: &'a str,
}

pub(crate) fn parse_packet(text: &str) -> Option<Packet<'_>> {
    let kind = *text.as_bytes().first()?;
    if !kind.is_ascii_digit() {
        return None;
    }
    let mut rest = text.get(1..)?;
    // Binary packets carry `<attachments>-` before the namespace.
    if matches!(kind, b'5' | b'6')
        && let Some(dash) = rest.find('-')
    {
        rest = rest.get(dash + 1..)?;
    }
    let namespace = if rest.starts_with('/') {
        let end = rest.find(',').unwrap_or(rest.len());
        let namespace = rest.get(..end)?;
        rest = rest.get(end..)?.strip_prefix(',').unwrap_or_default();
        namespace
    } else {
        "/"
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let ack_id = rest.get(..digits)?.parse().ok();
    Some(Packet {
        kind: kind - b'0',
        namespace,
        ack_id,
        data: rest.get(digits..)?,
    })
}

/// The `[event, ...args]` packet as a log message, or `None` for other packet kinds.
fn event_message(packet: &Packet<'_>) -> Option<Message> {
    // 5 and 6 are the binary event and ack: their data holds attachment placeholders.
    let event = match packet.kind {
        2 | 5 => serde_json::from_str::<Vec<serde_json::Value>>(packet.data)
            .ok()?
            .first()?
            .as_str()?
            .to_string(),
        3 | 6 => String::new(),
        _ => return None,
    };
    let bytes = packet.data.as_bytes().to_vec();
    Some(Message {
        at: now_millis(),
        kind: SessionMessageKind::Event,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        payload: Payload::Inline(bytes),
        fields: ProtocolFields::SocketIo {
            event,
            ack_id: packet.ack_id,
        },
    })
}

/// The server's `connect_error` text: `{"message": …}` (v5) or a bare string (v4).
fn connect_error_message(data: &str) -> String {
    let value = serde_json::from_str::<serde_json::Value>(data).ok();
    let message = match &value {
        Some(serde_json::Value::Object(object)) => object
            .get("message")
            .and_then(|message| message.as_str())
            .map(str::to_string),
        Some(serde_json::Value::String(text)) => Some(text.clone()),
        _ => None,
    };
    message.unwrap_or_else(|| "no reason given".to_string())
}

fn text_of(message: &Message) -> Option<&str> {
    match (&message.payload, message.kind) {
        (Payload::Inline(bytes), SessionMessageKind::Text) => std::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

async fn run(
    mut inner: SessionStream,
    handle: SocketIoHandle,
    version: SocketIoVersion,
    connect_packet: Option<String>,
    timeout: Duration,
    mut events: mpsc::Sender<SessionEvent>,
    mut alive: oneshot::Receiver<()>,
) {
    let namespace = handle.namespace.clone();
    let mut details = None;
    let mut connected = false;
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    // Engine.IO 3 only: the open packet's intervals, and whether a ping awaits its pong.
    let mut client_pings: Option<(Duration, Duration)> = None;
    let mut awaiting_pong = false;
    let ping_timer = tokio::time::sleep(IDLE);
    tokio::pin!(ping_timer);
    loop {
        let event = tokio::select! {
            // Dropping `inner` with this task closes the transport.
            _ = &mut alive => return,
            () = &mut deadline, if !connected => {
                let message = format!(
                    "The Socket.IO server did not accept the connection to {namespace} within {} ms. \
                     Check the URL, path and namespace, or raise the handshake timeout.",
                    timeout.as_millis()
                );
                finish(&mut events, Some(message), CloseReason::Client).await;
                return;
            }
            () = &mut ping_timer, if client_pings.is_some() => {
                let Some((_, ping_timeout)) = client_pings else {
                    continue;
                };
                if awaiting_pong {
                    let message = format!(
                        "The Socket.IO server did not answer a ping within {} ms, so the \
                         connection is considered lost. Check the network or the server.",
                        ping_timeout.as_millis()
                    );
                    handle.session.close(1000, "");
                    finish(&mut events, Some(message), server_reason("ping timeout")).await;
                    return;
                }
                handle.send_packet("2".to_string());
                awaiting_pong = true;
                ping_timer.as_mut().reset(tokio::time::Instant::now() + ping_timeout);
                continue;
            }
            event = inner.next() => event,
        };
        let forward = match event {
            None => return,
            Some(SessionEvent::Connected { details: transport }) => {
                details = Some(transport);
                None
            }
            Some(SessionEvent::Sent(message)) => text_of(&message)
                .and_then(|text| text.strip_prefix('4'))
                .and_then(parse_packet)
                .and_then(|packet| event_message(&packet))
                .map(SessionEvent::Sent),
            Some(SessionEvent::Received(message)) => {
                let Some(text) = text_of(&message) else {
                    log::debug!("a Socket.IO binary frame is not decoded yet");
                    continue;
                };
                match text.as_bytes().first() {
                    Some(b'0') => {
                        if version.heartbeat() == Heartbeat::ClientPings {
                            let intervals = open_intervals(text.get(1..).unwrap_or_default());
                            client_pings = Some(intervals);
                            ping_timer
                                .as_mut()
                                .reset(tokio::time::Instant::now() + intervals.0);
                        }
                        if let Some(packet) = &connect_packet {
                            handle.send_packet(packet.clone());
                        }
                        None
                    }
                    Some(b'2') if version.heartbeat() == Heartbeat::ServerPings => {
                        handle.send_packet("3".to_string());
                        None
                    }
                    Some(b'3') if version.heartbeat() == Heartbeat::ClientPings => {
                        if let Some((interval, _)) = client_pings {
                            awaiting_pong = false;
                            ping_timer
                                .as_mut()
                                .reset(tokio::time::Instant::now() + interval);
                        }
                        None
                    }
                    Some(b'1') => {
                        let reason = server_reason(TRANSPORT_CLOSE);
                        finish(&mut events, None, reason).await;
                        return;
                    }
                    Some(b'4') => {
                        let Some(packet) = text.get(1..).and_then(parse_packet) else {
                            continue;
                        };
                        if packet.namespace != namespace {
                            continue;
                        }
                        match packet.kind {
                            0 => {
                                connected = true;
                                details
                                    .take()
                                    .map(|details| SessionEvent::Connected { details })
                            }
                            1 => {
                                handle.session.close(1000, SERVER_DISCONNECT);
                                finish(&mut events, None, server_reason(SERVER_DISCONNECT)).await;
                                return;
                            }
                            4 => {
                                let reason = connect_error_message(packet.data);
                                let message = format!(
                                    "{}: the server refused the connection to \
                                     {namespace}: {reason}. Check the auth payload and namespace.",
                                    version.refusal_label()
                                );
                                handle.session.close(1000, "");
                                finish(&mut events, Some(message), server_reason(&reason)).await;
                                return;
                            }
                            _ => event_message(&packet).map(SessionEvent::Received),
                        }
                    }
                    _ => None,
                }
            }
            Some(SessionEvent::Closed {
                reason: CloseReason::Server { code, reason },
            }) if connected => Some(SessionEvent::Closed {
                reason: CloseReason::Server {
                    code,
                    reason: if reason.is_empty() {
                        TRANSPORT_CLOSE.to_string()
                    } else {
                        reason
                    },
                },
            }),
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

/// Far enough ahead that a disarmed timer never fires during a session.
const IDLE: Duration = Duration::from_secs(60 * 60 * 24 * 365);

/// Engine.IO 3 defaults when the open packet omits them.
const DEFAULT_PING_INTERVAL: Duration = Duration::from_millis(25_000);
const DEFAULT_PING_TIMEOUT: Duration = Duration::from_millis(5_000);

/// `pingInterval` and `pingTimeout` from the Engine.IO open packet's JSON.
fn open_intervals(data: &str) -> (Duration, Duration) {
    let value = serde_json::from_str::<serde_json::Value>(data).ok();
    let field = |name: &str, default: Duration| {
        value
            .as_ref()
            .and_then(|value| value.get(name))
            .and_then(serde_json::Value::as_u64)
            .filter(|millis| *millis > 0)
            .map_or(default, Duration::from_millis)
    };
    (
        field("pingInterval", DEFAULT_PING_INTERVAL),
        field("pingTimeout", DEFAULT_PING_TIMEOUT),
    )
}

fn server_reason(reason: &str) -> CloseReason {
    CloseReason::Server {
        code: None,
        reason: reason.to_string(),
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
    if events.send(SessionEvent::Closed { reason }).await.is_err() {
        log::debug!("a Socket.IO session ended after its stream was dropped");
    }
}

#[cfg(test)]
#[path = "socketio_tests.rs"]
mod tests;
