//! Opening a WebSocket session (REQ-WS-01, PRD §9): [`connect`] builds the upgrade request
//! from a [`WebSocketRequest`] — headers, query params, subprotocols and Basic, Bearer or
//! API key auth through `http_engine`'s auth helper — dials through the configured proxy,
//! wraps the stream in TLS with the configured certificates, and returns a
//! [`SessionHandle`] and a [`SessionStream`] of [`SessionEvent`]s.
//!
//! - The session runs as one task on the tokio runtime handle passed in (`gpui_tokio`'s
//!   in the app). It ends when the server closes, the connection fails, the handle asks
//!   for a close, or the [`SessionStream`] is dropped: dropping the stream sends a normal
//!   close (1000) and drops the socket, so a closed view never leaves a socket open.
//! - Events carry the raw handshake headers; their `Debug` is redacted, and whoever stores
//!   or exports them redacts with the session's secrets (`SessionEvent::redacted`).
//!   Nothing here logs a header, URL query or payload.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{SystemTime, UNIX_EPOCH};

use api_model::{
    Auth, CloseReason, ConnectionDetails, EffectiveAuth, Message, Payload, ProtocolFields,
    SessionError, SessionEvent, SessionMessageKind, WebSocketOpcode, WebSocketRequest,
    effective_auth,
};
use futures::channel::{mpsc, oneshot};
use futures::{FutureExt, SinkExt, Stream, StreamExt};
use http_engine::{
    AppliedAuth, Header, RequestBody, ResolvedRequest, SendSettings, TransportError,
};
use secrets::SecretStore;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::{Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{Connector, tungstenite};

use crate::handshake::{HandshakeError, handshake_failure};
use crate::tls_provider::ensure_crypto_provider;

/// How many events wait for the reader before the session stops reading the socket.
const EVENT_BUFFER: usize = 64;

/// Where and how a session connects: the merged send settings (timeout, TLS verification,
/// proxy, certificates, CA bundle), the keychain the proxy credentials and PFX passphrases
/// are read from, and the tokio runtime the session runs on.
pub struct ConnectNetwork {
    pub settings: SendSettings,
    pub secret_store: Option<Arc<dyn SecretStore>>,
    pub runtime: tokio::runtime::Handle,
}

enum Command {
    Send(Message),
    Close { code: u16, reason: String },
}

/// Sends messages on an open session and closes it. Cheap to clone; every clone talks to
/// the same session. Commands after the session ended are ignored.
#[derive(Clone)]
pub struct SessionHandle {
    commands: mpsc::UnboundedSender<Command>,
}

impl SessionHandle {
    /// Queue `message` for sending. It shows as [`SessionEvent::Sent`] once on the wire.
    pub fn send(&self, message: Message) {
        self.command(Command::Send(message));
    }

    /// Close the session with `code` and `reason` (RFC 6455 §7.4).
    pub fn close(&self, code: u16, reason: impl Into<String>) {
        self.command(Command::Close {
            code,
            reason: reason.into(),
        });
    }

    fn command(&self, command: Command) {
        if self.commands.unbounded_send(command).is_err() {
            log::debug!("a command reached a WebSocket session that already ended");
        }
    }
}

/// The session's events, in order. Dropping it closes the connection.
pub struct SessionStream {
    events: mpsc::Receiver<SessionEvent>,
    /// Dropped with the stream; the session task sees the cancellation and closes.
    _alive: oneshot::Sender<()>,
}

impl Stream for SessionStream {
    type Item = SessionEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<SessionEvent>> {
        self.events.poll_next_unpin(cx)
    }
}

/// Open the session `request` describes. Its fields must already be variable-resolved.
/// `ancestors` are the parents' auths, nearest first, for an inherited auth.
///
/// # Errors
///
/// A [`TransportError`] phrased for the user when the upgrade request cannot be built:
/// an invalid URL, header or subprotocol, or an auth kind sessions do not support yet.
/// Failures after this point (DNS, proxy, TLS, a refused upgrade) arrive on the stream as
/// [`SessionEvent::Error`] followed by [`SessionEvent::Closed`].
pub fn connect(
    request: &WebSocketRequest,
    ancestors: &[&Auth],
    network: ConnectNetwork,
) -> Result<(SessionHandle, SessionStream), TransportError> {
    let upgrade = upgrade_request(request, ancestors, &network.settings)?;
    let (commands_tx, commands_rx) = mpsc::unbounded();
    let (events_tx, events_rx) = mpsc::channel(EVENT_BUFFER);
    let (alive_tx, alive_rx) = oneshot::channel();
    let target = request.url.clone();
    network.runtime.spawn(run(
        upgrade,
        target,
        network.settings,
        network.secret_store,
        commands_rx,
        events_tx,
        alive_rx,
    ));
    Ok((
        SessionHandle {
            commands: commands_tx,
        },
        SessionStream {
            events: events_rx,
            _alive: alive_tx,
        },
    ))
}

/// The upgrade request: URL with params and any API key in the query, the user's headers
/// in order, the auth header and the offered subprotocols.
fn upgrade_request(
    request: &WebSocketRequest,
    ancestors: &[&Auth],
    settings: &SendSettings,
) -> Result<Request, TransportError> {
    let headers = request
        .headers
        .iter()
        .filter(|row| row.enabled && !row.key.is_empty())
        .map(|row| Header {
            name: row.key.clone(),
            value: row.value.clone().unwrap_or_default(),
        })
        .collect();
    let mut resolved = ResolvedRequest::new(
        api_model::Method::Get,
        &request.url,
        headers,
        RequestBody::None,
        settings.clone(),
    )?;
    if !matches!(resolved.url.scheme(), "ws" | "wss") {
        return Err(TransportError::InvalidUrl {
            url: http_engine::url_for_display(&request.url),
        });
    }
    {
        let mut query = resolved.url.query_pairs_mut();
        for param in request
            .params
            .iter()
            .filter(|row| row.enabled && !row.key.is_empty())
        {
            query.append_pair(&param.key, param.value.as_deref().unwrap_or_default());
        }
    }
    if resolved.url.query() == Some("") {
        resolved.url.set_query(None);
    }
    apply_session_auth(&mut resolved, request, ancestors)?;

    let mut upgrade =
        resolved
            .url
            .as_str()
            .into_client_request()
            .map_err(|_| TransportError::InvalidUrl {
                url: http_engine::url_for_display(&request.url),
            })?;
    let upgrade_headers = upgrade.headers_mut();
    for header in &resolved.headers {
        let name = HeaderName::from_bytes(header.name.as_bytes()).map_err(|_| {
            TransportError::Protocol {
                detail: format!("The header name `{}` is not valid.", header.name),
            }
        })?;
        // The value can be a credential: the message names the header, never the value.
        let value = HeaderValue::from_str(&header.value).map_err(|_| TransportError::Protocol {
            detail: format!("The value of header `{}` is not valid.", header.name),
        })?;
        upgrade_headers.append(name, value);
    }
    let subprotocols: Vec<&str> = request
        .subprotocols
        .iter()
        .map(|protocol| protocol.trim())
        .filter(|protocol| !protocol.is_empty())
        .collect();
    if !subprotocols.is_empty() {
        let value = HeaderValue::from_str(&subprotocols.join(", ")).map_err(|_| {
            TransportError::Protocol {
                detail: "A subprotocol name is not valid.".to_string(),
            }
        })?;
        upgrade_headers.insert("sec-websocket-protocol", value);
    }
    Ok(upgrade)
}

/// Basic, Bearer and API key (header or query) go through `http_engine::apply_auth`; the
/// kinds that need a request/response exchange (Digest, OAuth 2.0, signatures) are refused
/// rather than sent without credentials.
fn apply_session_auth(
    resolved: &mut ResolvedRequest,
    request: &WebSocketRequest,
    ancestors: &[&Auth],
) -> Result<(), TransportError> {
    let mut chain = vec![&request.auth];
    chain.extend_from_slice(ancestors);
    let (effective, _source) = effective_auth(&chain);
    match effective {
        EffectiveAuth::None
        | EffectiveAuth::Basic { .. }
        | EffectiveAuth::Bearer { .. }
        | EffectiveAuth::ApiKey { .. } => {}
        _ => {
            return Err(TransportError::Protocol {
                detail: "WebSocket connections support Basic, Bearer and API key auth. \
                         Choose one of those, or No Auth."
                    .to_string(),
            });
        }
    }
    match http_engine::apply_auth(resolved, &request.auth, ancestors, str::to_string) {
        AppliedAuth::None | AppliedAuth::Applied => Ok(()),
        AppliedAuth::Unsupported { kind } => Err(TransportError::Protocol {
            detail: format!("The auth type `{kind}` is not supported for WebSocket yet."),
        }),
        AppliedAuth::Incomplete { kind, missing } => Err(TransportError::Protocol {
            detail: format!("{kind} auth needs a {missing}; fill it in or choose No Auth."),
        }),
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn run(
    upgrade: Request,
    target: String,
    settings: SendSettings,
    secret_store: Option<Arc<dyn SecretStore>>,
    commands: mpsc::UnboundedReceiver<Command>,
    mut events: mpsc::Sender<SessionEvent>,
    alive: oneshot::Receiver<()>,
) {
    if events
        .send(SessionEvent::Connecting { target })
        .await
        .is_err()
    {
        return;
    }
    let request_headers = header_pairs(upgrade.headers());
    let handshake = handshake(upgrade, &settings, secret_store);
    let mut alive = alive.fuse();
    let connected = futures::select! {
        result = Box::pin(handshake).fuse() => result,
        _ = alive => return,
    };
    match connected {
        Ok((socket, response)) => {
            let details = ConnectionDetails {
                request_headers,
                response_status: Some(response.status().as_u16()),
                response_headers: header_pairs(response.headers()),
                protocol: response
                    .headers()
                    .get("sec-websocket-protocol")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_string),
            };
            if events
                .send(SessionEvent::Connected { details })
                .await
                .is_err()
            {
                return;
            }
            pump(socket, commands, events, alive).await;
        }
        Err(error) => {
            let reason = match &error {
                HandshakeError::UpgradeRefused { status, .. } => {
                    CloseReason::Refused { status: *status }
                }
                HandshakeError::Transport(_) => CloseReason::Lost,
            };
            let message = error.session_error().message;
            finish(&mut events, Some(message), reason).await;
        }
    }
}

async fn handshake(
    upgrade: Request,
    settings: &SendSettings,
    secret_store: Option<Arc<dyn SecretStore>>,
) -> Result<(Socket, Response), HandshakeError> {
    let url = url::Url::parse(&upgrade.uri().to_string())
        .map_err(|_| TransportError::InvalidUrl { url: String::new() })?;
    let work = async {
        let stream =
            http_engine::session_network::dial(settings, &url, secret_store.clone()).await?;
        let connector = if url.scheme() == "wss" {
            ensure_crypto_provider();
            Connector::Rustls(
                http_engine::session_network::tls_config(settings, &url, secret_store).await?,
            )
        } else {
            Connector::Plain
        };
        tokio_tungstenite::client_async_tls_with_config(upgrade, stream, None, Some(connector))
            .await
            .map_err(handshake_failure)
    };
    tokio::time::timeout(settings.timeout, work)
        .await
        .map_err(|_| TransportError::Timeout {
            after: settings.timeout,
        })?
}

/// Move frames both ways until either side ends the session.
async fn pump(
    socket: Socket,
    mut commands: mpsc::UnboundedReceiver<Command>,
    mut events: mpsc::Sender<SessionEvent>,
    mut alive: futures::future::Fuse<oneshot::Receiver<()>>,
) {
    let (mut sink, frames) = socket.split();
    let mut frames = frames.fuse();
    loop {
        futures::select! {
            _ = alive => {
                let frame = CloseFrame { code: CloseCode::Normal, reason: "".into() };
                if sink.send(tungstenite::Message::Close(Some(frame))).await.is_err() {
                    log::debug!("a dropped WebSocket session closed without a close frame");
                }
                return;
            }
            command = commands.next() => match command {
                Some(Command::Send(message)) => {
                    let Some(frame) = outgoing_frame(&message) else {
                        let error = "A spilled payload cannot be sent from memory.".to_string();
                        if events.send(SessionEvent::Error(SessionError { message: error })).await.is_err() {
                            return;
                        }
                        continue;
                    };
                    if sink.send(frame).await.is_err() {
                        finish(&mut events, Some("The message could not be sent: the connection is lost.".to_string()), CloseReason::Lost).await;
                        return;
                    }
                    if events.send(SessionEvent::Sent(message)).await.is_err() {
                        return;
                    }
                }
                Some(Command::Close { code, reason }) => {
                    let frame = CloseFrame { code: CloseCode::from(code), reason: reason.into() };
                    if sink.send(tungstenite::Message::Close(Some(frame))).await.is_err() {
                        log::debug!("a WebSocket close frame could not be sent");
                    }
                    finish(&mut events, None, CloseReason::Client).await;
                    return;
                }
                // Every handle is gone (the fused stream is skipped from now on); the stream
                // still decides when the session ends.
                None => {}
            },
            frame = frames.next() => match frame {
                Some(Ok(tungstenite::Message::Close(frame))) => {
                    let reason = CloseReason::Server {
                        code: frame.as_ref().map(|frame| u16::from(frame.code)),
                        reason: frame.map(|frame| frame.reason.to_string()).unwrap_or_default(),
                    };
                    finish(&mut events, None, reason).await;
                    return;
                }
                Some(Ok(frame)) => {
                    if let Some(message) = incoming_message(frame)
                        && events.send(SessionEvent::Received(message)).await.is_err()
                    {
                        return;
                    }
                }
                Some(Err(_)) | None => {
                    finish(&mut events, Some("The connection was lost.".to_string()), CloseReason::Lost).await;
                    return;
                }
            },
        }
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
        log::debug!("a WebSocket session ended after its stream was dropped");
    }
}

fn outgoing_frame(message: &Message) -> Option<tungstenite::Message> {
    let Payload::Inline(bytes) = &message.payload else {
        return None;
    };
    Some(match message.kind {
        SessionMessageKind::Binary => tungstenite::Message::binary(bytes.clone()),
        _ => tungstenite::Message::text(String::from_utf8_lossy(bytes).into_owned()),
    })
}

fn incoming_message(frame: tungstenite::Message) -> Option<Message> {
    let (kind, opcode, bytes) = match frame {
        tungstenite::Message::Text(text) => (
            SessionMessageKind::Text,
            WebSocketOpcode::Text,
            text.as_bytes().to_vec(),
        ),
        tungstenite::Message::Binary(bytes) => (
            SessionMessageKind::Binary,
            WebSocketOpcode::Binary,
            bytes.to_vec(),
        ),
        tungstenite::Message::Ping(bytes) => (
            SessionMessageKind::Binary,
            WebSocketOpcode::Ping,
            bytes.to_vec(),
        ),
        tungstenite::Message::Pong(bytes) => (
            SessionMessageKind::Binary,
            WebSocketOpcode::Pong,
            bytes.to_vec(),
        ),
        tungstenite::Message::Close(_) | tungstenite::Message::Frame(_) => return None,
    };
    Some(Message {
        at: now_millis(),
        kind,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        payload: Payload::Inline(bytes),
        fields: ProtocolFields::WebSocket { opcode },
    })
}

fn header_pairs(headers: &tungstenite::http::HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect()
}

pub(crate) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod tests;
