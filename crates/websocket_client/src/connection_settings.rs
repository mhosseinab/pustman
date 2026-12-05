//! WebSocket connection settings: how long the opening handshake may take, how many
//! times a lost connection is re-dialled, and the largest message the session accepts.
//!
//! - The settings are saved with the request in its existing settings field
//!   ([`api_model::RequestSettings`]), under the `websocket` key of its preserved extra
//!   fields, so the request model gains no new variant or field.
//! - [`connect_with_settings`] enforces them around [`connect`]: the handshake timeout
//!   replaces the send timeout for the upgrade, a message over the limit closes the
//!   session with 1009 (Message Too Big) and a named error, and a connection that is lost
//!   (never a user, server or refused close) is re-dialled up to `reconnect_attempts`
//!   times, each attempt shown in the session log and logged.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, CloseReason, RequestSettings, SessionError, SessionEvent, WebSocketRequest};
use futures::channel::{mpsc, oneshot};
use futures::{FutureExt, SinkExt, Stream, StreamExt};
use http_engine::TransportError;
use serde_json::{Map, Value};

use crate::connect::{ConnectNetwork, SessionHandle, SessionStream, connect};

/// The key under [`RequestSettings::extra`] the settings are saved at.
const SETTINGS_KEY: &str = "websocket";
const HANDSHAKE_TIMEOUT_KEY: &str = "handshakeTimeoutMs";
const RECONNECT_ATTEMPTS_KEY: &str = "reconnectAttempts";
const MAX_MESSAGE_SIZE_KEY: &str = "maxMessageSize";

/// RFC 6455 §7.4.1: the endpoint received a message too big for it to process.
const MESSAGE_TOO_BIG: u16 = 1009;
const EVENT_BUFFER: usize = 64;

/// A WebSocket request's connection settings. `None` inherits: the send timeout for the
/// handshake, no limit beyond the protocol library's own for message size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WebSocketSettings {
    pub handshake_timeout: Option<Duration>,
    /// How many times a lost connection is re-dialled. 0 (the default) never reconnects.
    pub reconnect_attempts: u32,
    /// The largest received message, in bytes.
    pub max_message_size: Option<u64>,
}

impl WebSocketSettings {
    /// The settings saved in `settings`; missing or malformed values read as the default.
    pub fn from_request_settings(settings: Option<&RequestSettings>) -> Self {
        let Some(Value::Object(saved)) = settings.and_then(|s| s.extra.get(SETTINGS_KEY)) else {
            return Self::default();
        };
        let number = |key: &str| saved.get(key).and_then(Value::as_u64);
        Self {
            handshake_timeout: number(HANDSHAKE_TIMEOUT_KEY).map(Duration::from_millis),
            reconnect_attempts: number(RECONNECT_ATTEMPTS_KEY)
                .map(|attempts| u32::try_from(attempts).unwrap_or(u32::MAX))
                .unwrap_or_default(),
            max_message_size: number(MAX_MESSAGE_SIZE_KEY),
        }
    }

    /// Save into `settings`. Defaults are not written, and all-default settings remove the
    /// key, so a request that changes nothing keeps its saved form byte-for-byte.
    pub fn save_to(&self, settings: &mut RequestSettings) {
        let mut saved = Map::new();
        if let Some(timeout) = self.handshake_timeout {
            let millis = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
            saved.insert(HANDSHAKE_TIMEOUT_KEY.to_string(), millis.into());
        }
        if self.reconnect_attempts > 0 {
            saved.insert(
                RECONNECT_ATTEMPTS_KEY.to_string(),
                self.reconnect_attempts.into(),
            );
        }
        if let Some(size) = self.max_message_size {
            saved.insert(MAX_MESSAGE_SIZE_KEY.to_string(), size.into());
        }
        if saved.is_empty() {
            settings.extra.remove(SETTINGS_KEY);
        } else {
            settings
                .extra
                .insert(SETTINGS_KEY.to_string(), Value::Object(saved));
        }
    }
}

/// A received message larger than [`WebSocketSettings::max_message_size`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageTooLarge {
    pub size: u64,
    pub limit: u64,
}

impl fmt::Display for MessageTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Message too large: {} bytes is over the maximum message size of {} bytes. \
             The connection was closed.",
            self.size, self.limit
        )
    }
}

/// Sends on and closes a session opened with [`connect_with_settings`]; after a reconnect
/// it talks to the new connection.
#[derive(Clone)]
pub struct SettingsSessionHandle {
    current: Arc<Mutex<SessionHandle>>,
}

impl SettingsSessionHandle {
    pub fn send(&self, message: api_model::Message) {
        if let Ok(handle) = self.current.lock() {
            handle.send(message);
        }
    }

    pub fn close(&self, code: u16, reason: impl Into<String>) {
        if let Ok(handle) = self.current.lock() {
            handle.close(code, reason);
        }
    }
}

/// Every connection's events, in order. Dropping it closes the current connection.
pub struct SettingsSessionStream {
    events: mpsc::Receiver<SessionEvent>,
    _alive: oneshot::Sender<()>,
}

impl Stream for SettingsSessionStream {
    type Item = SessionEvent;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<SessionEvent>> {
        self.events.poll_next_unpin(cx)
    }
}

/// [`connect`] with `settings` enforced.
///
/// # Errors
///
/// The [`TransportError`] [`connect`] returns when the upgrade request cannot be built.
pub fn connect_with_settings(
    request: &WebSocketRequest,
    ancestors: &[&Auth],
    mut network: ConnectNetwork,
    settings: WebSocketSettings,
) -> Result<(SettingsSessionHandle, SettingsSessionStream), TransportError> {
    if let Some(timeout) = settings.handshake_timeout {
        network.settings.timeout = timeout;
    }
    let runtime = network.runtime.clone();
    let redial = Redial {
        request: request.clone(),
        ancestors: ancestors.iter().map(|auth| (*auth).clone()).collect(),
        network,
    };
    let (handle, stream) = redial.connect()?;
    let current = Arc::new(Mutex::new(handle));
    let (events_tx, events_rx) = mpsc::channel(EVENT_BUFFER);
    let (alive_tx, alive_rx) = oneshot::channel();
    runtime.spawn(supervise(
        redial,
        settings,
        current.clone(),
        stream,
        events_tx,
        alive_rx,
    ));
    Ok((
        SettingsSessionHandle { current },
        SettingsSessionStream {
            events: events_rx,
            _alive: alive_tx,
        },
    ))
}

/// What is needed to dial the same session again.
struct Redial {
    request: WebSocketRequest,
    ancestors: Vec<Auth>,
    network: ConnectNetwork,
}

impl Redial {
    fn connect(&self) -> Result<(SessionHandle, SessionStream), TransportError> {
        let ancestors: Vec<&Auth> = self.ancestors.iter().collect();
        let network = ConnectNetwork {
            settings: self.network.settings.clone(),
            secret_store: self.network.secret_store.clone(),
            runtime: self.network.runtime.clone(),
        };
        connect(&self.request, &ancestors, network)
    }
}

async fn supervise(
    redial: Redial,
    settings: WebSocketSettings,
    current: Arc<Mutex<SessionHandle>>,
    mut stream: SessionStream,
    mut events: mpsc::Sender<SessionEvent>,
    alive: oneshot::Receiver<()>,
) {
    let mut alive = alive.fuse();
    let mut reconnects = 0;
    loop {
        let event = futures::select! {
            event = stream.next().fuse() => event,
            // Returning drops the inner stream, which closes the connection.
            _ = alive => return,
        };
        let Some(event) = event else { return };
        let event = match event {
            SessionEvent::Received(message) => {
                if let Some(limit) = settings.max_message_size
                    && message.size > limit
                {
                    let error = MessageTooLarge {
                        size: message.size,
                        limit,
                    };
                    if let Ok(handle) = current.lock() {
                        handle.close(MESSAGE_TOO_BIG, "Message Too Big");
                    }
                    SessionEvent::Error(SessionError {
                        message: error.to_string(),
                    })
                } else {
                    SessionEvent::Received(message)
                }
            }
            SessionEvent::Closed {
                reason: CloseReason::Lost,
            } if reconnects < settings.reconnect_attempts => {
                reconnects += 1;
                log::info!(
                    "WebSocket connection lost; reconnecting (attempt {reconnects} of {})",
                    settings.reconnect_attempts
                );
                let notice = SessionEvent::Error(SessionError {
                    message: format!(
                        "The connection was lost. Reconnecting (attempt {reconnects} of {}).",
                        settings.reconnect_attempts
                    ),
                });
                if events.send(notice).await.is_err() {
                    return;
                }
                match redial.connect() {
                    Ok((handle, next)) => {
                        if let Ok(mut current) = current.lock() {
                            *current = handle;
                        }
                        stream = next;
                        continue;
                    }
                    Err(error) => {
                        let failed = SessionEvent::Error(SessionError {
                            message: error.to_string(),
                        });
                        if events.send(failed).await.is_err() {
                            return;
                        }
                        SessionEvent::Closed {
                            reason: CloseReason::Lost,
                        }
                    }
                }
            }
            event => event,
        };
        if events.send(event).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
#[path = "connection_settings_tests.rs"]
mod tests;
