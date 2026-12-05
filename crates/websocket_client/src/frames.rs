//! Messages and close on an open WebSocket session (REQ-WS-03, REQ-WS-05).
//!
//! - [`compose`] turns what the user typed into a [`Message`]: Text as is, JSON after
//!   validation (an error names line and column), Binary decoded from Base64 or hex.
//!   [`compose_file`] reads a file on a blocking task of the session's runtime.
//! - [`FrameSession`] wraps the [`SessionHandle`] and [`SessionStream`] of
//!   [`crate::connect::connect`] and yields [`FrameEvent`]s: received ping and pong are
//!   flagged `control` so the log can hide them, and a close — local or remote — becomes
//!   [`FrameEvent::Closed`] with its code and reason.
//!
//! Nothing here logs a payload or a close reason.

use std::fmt;
use std::path::PathBuf;

use api_model::{
    CloseReason, ConnectionDetails, Message, Payload, ProtocolFields, SessionError, SessionEvent,
    SessionMessageKind, WebSocketOpcode,
};
use base64::Engine as _;
use futures::StreamExt;
use futures::stream::BoxStream;

use crate::connect::{SessionHandle, SessionStream};
use crate::connection_settings::{SettingsSessionHandle, SettingsSessionStream};

/// The largest close reason RFC 6455 §5.5 allows: a control frame payload is at most 125
/// bytes, two of which are the code.
const MAX_CLOSE_REASON_BYTES: usize = 123;

/// What the user composed, before it becomes a [`Message`].
#[derive(Clone)]
pub enum Composer {
    Text(String),
    Json(String),
    Base64(String),
    Hex(String),
}

// The composed text can hold a credential; Debug shows the kind and length only.
impl fmt::Debug for Composer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, text) = match self {
            Self::Text(text) => ("Text", text),
            Self::Json(text) => ("Json", text),
            Self::Base64(text) => ("Base64", text),
            Self::Hex(text) => ("Hex", text),
        };
        write!(f, "{kind}({} bytes)", text.len())
    }
}

/// Why a composed message or a close request cannot be sent. Its `Display` is the message
/// shown to the user; it never quotes the payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposeError {
    InvalidJson { line: usize, column: usize },
    InvalidBase64,
    InvalidHex,
    File { detail: String },
    InvalidCloseCode { code: u16 },
    CloseReasonTooLong { bytes: usize },
}

impl fmt::Display for ComposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson { line, column } => write!(
                f,
                "The JSON is not valid at line {line}, column {column}. Fix it, or send it as Text."
            ),
            Self::InvalidBase64 => {
                f.write_str("The Base64 is not valid. Check for stray characters or padding.")
            }
            Self::InvalidHex => {
                f.write_str("The hex is not valid. Use pairs of 0-9 and a-f; spaces are ignored.")
            }
            Self::File { detail } => write!(f, "The file could not be read: {detail}"),
            Self::InvalidCloseCode { code } => write!(
                f,
                "Close code {code} cannot be sent. Use 1000-1003, 1007-1014 or 3000-4999."
            ),
            Self::CloseReasonTooLong { bytes } => write!(
                f,
                "The close reason is {bytes} bytes; at most {MAX_CLOSE_REASON_BYTES} fit. Shorten it."
            ),
        }
    }
}

impl std::error::Error for ComposeError {}

/// The message `composer` describes, ready for [`FrameSession::send`].
///
/// # Errors
///
/// Invalid JSON (with its line and column), Base64 or hex.
pub fn compose(composer: &Composer) -> Result<Message, ComposeError> {
    let (kind, bytes) = match composer {
        Composer::Text(text) => (SessionMessageKind::Text, text.as_bytes().to_vec()),
        Composer::Json(text) => {
            if let Err(error) = serde_json::from_slice::<serde_json::Value>(text.as_bytes()) {
                return Err(ComposeError::InvalidJson {
                    line: error.line(),
                    column: error.column(),
                });
            }
            (SessionMessageKind::Json, text.as_bytes().to_vec())
        }
        Composer::Base64(text) => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(without_whitespace(text))
                .map_err(|_| ComposeError::InvalidBase64)?;
            (SessionMessageKind::Binary, bytes)
        }
        Composer::Hex(text) => {
            let bytes =
                hex::decode(without_whitespace(text)).map_err(|_| ComposeError::InvalidHex)?;
            (SessionMessageKind::Binary, bytes)
        }
    };
    Ok(outgoing(kind, bytes))
}

/// A Binary message with the contents of `path`, read on a blocking task of `runtime` so
/// the caller's executor never waits on the disk.
///
/// # Errors
///
/// When the file cannot be read.
pub async fn compose_file(
    path: PathBuf,
    runtime: &tokio::runtime::Handle,
) -> Result<Message, ComposeError> {
    let bytes = runtime
        .spawn_blocking(move || std::fs::read(path))
        .await
        .map_err(|_| ComposeError::File {
            detail: "the read was interrupted.".to_string(),
        })?
        .map_err(|error| ComposeError::File {
            detail: error.to_string(),
        })?;
    Ok(outgoing(SessionMessageKind::Binary, bytes))
}

fn without_whitespace(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn outgoing(kind: SessionMessageKind, bytes: Vec<u8>) -> Message {
    let opcode = match kind {
        SessionMessageKind::Binary => WebSocketOpcode::Binary,
        _ => WebSocketOpcode::Text,
    };
    Message {
        at: crate::connect::now_millis(),
        kind,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        payload: Payload::Inline(bytes),
        fields: ProtocolFields::WebSocket { opcode },
    }
}

/// Whether `message` is a ping or pong, which the log shows only behind a toggle.
pub fn is_control(message: &Message) -> bool {
    matches!(
        message.fields,
        ProtocolFields::WebSocket {
            opcode: WebSocketOpcode::Ping | WebSocketOpcode::Pong
        }
    )
}

/// Who ended the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseInitiator {
    Client,
    Server,
    /// The connection dropped without a close handshake.
    Lost,
    /// The server refused the upgrade; the close's `code` is its HTTP status.
    Refused,
}

/// One event of a [`FrameSession`].
pub enum FrameEvent {
    Connecting {
        target: String,
    },
    Connected {
        details: ConnectionDetails,
    },
    Sent(Message),
    /// A received frame; `control` is set for ping and pong.
    Received {
        message: Message,
        control: bool,
    },
    Error(SessionError),
    /// The session ended. `code` and `reason` are the ones sent (local close) or received
    /// (server close); a lost connection has neither.
    Closed {
        initiator: CloseInitiator,
        code: Option<u16>,
        reason: String,
    },
}

// The close reason is free text; the other variants delegate to redacted Debug impls.
impl fmt::Debug for FrameEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connecting { target } => fmt::Debug::fmt(
                &SessionEvent::Connecting {
                    target: target.clone(),
                },
                f,
            ),
            Self::Connected { details } => f.debug_tuple("Connected").field(details).finish(),
            Self::Sent(message) => f.debug_tuple("Sent").field(message).finish(),
            Self::Received { message, control } => f
                .debug_struct("Received")
                .field("message", message)
                .field("control", control)
                .finish(),
            Self::Error(error) => f.debug_tuple("Error").field(error).finish(),
            Self::Closed {
                initiator,
                code,
                reason,
            } => f
                .debug_struct("Closed")
                .field("initiator", initiator)
                .field("code", code)
                .field("reason_len", &reason.len())
                .finish(),
        }
    }
}

/// An open session that sends composed messages, closes with a code and reason, and
/// reports [`FrameEvent`]s. Dropping it closes the connection (see [`SessionStream`]).
pub struct FrameSession {
    handle: Handle,
    stream: BoxStream<'static, SessionEvent>,
    local_close: Option<(u16, String)>,
}

/// The session's sender: a plain [`connect`](crate::connect::connect) one, or one of
/// [`crate::connection_settings::connect_with_settings`] that follows reconnects.
enum Handle {
    Plain(SessionHandle),
    Settings(SettingsSessionHandle),
}

impl FrameSession {
    pub fn new(handle: SessionHandle, stream: SessionStream) -> Self {
        Self {
            handle: Handle::Plain(handle),
            stream: stream.boxed(),
            local_close: None,
        }
    }

    /// A session opened with [`crate::connection_settings::connect_with_settings`]: its
    /// 1009 close, the error naming it and every reconnect notice come through
    /// [`FrameSession::next`].
    pub fn from_settings_session(
        handle: SettingsSessionHandle,
        stream: SettingsSessionStream,
    ) -> Self {
        Self {
            handle: Handle::Settings(handle),
            stream: stream.boxed(),
            local_close: None,
        }
    }

    /// Queue `message`; it shows as [`FrameEvent::Sent`] once on the wire.
    pub fn send(&self, message: Message) {
        match &self.handle {
            Handle::Plain(handle) => handle.send(message),
            Handle::Settings(handle) => handle.send(message),
        }
    }

    /// Close with `code` and `reason`; [`FrameEvent::Closed`] reports both.
    ///
    /// # Errors
    ///
    /// A code that may not be sent (RFC 6455 §7.4) or a reason over 123 bytes; nothing is
    /// sent then.
    pub fn close(&mut self, code: u16, reason: impl Into<String>) -> Result<(), ComposeError> {
        let reason = reason.into();
        if !matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999) {
            return Err(ComposeError::InvalidCloseCode { code });
        }
        if reason.len() > MAX_CLOSE_REASON_BYTES {
            return Err(ComposeError::CloseReasonTooLong {
                bytes: reason.len(),
            });
        }
        self.local_close = Some((code, reason.clone()));
        match &self.handle {
            Handle::Plain(handle) => handle.close(code, reason),
            Handle::Settings(handle) => handle.close(code, reason),
        }
        Ok(())
    }

    /// The next event, or `None` once the session has ended.
    pub async fn next(&mut self) -> Option<FrameEvent> {
        let event = self.stream.next().await?;
        Some(match event {
            SessionEvent::Connecting { target } => FrameEvent::Connecting { target },
            SessionEvent::Connected { details } => FrameEvent::Connected { details },
            SessionEvent::Sent(message) => FrameEvent::Sent(message),
            SessionEvent::Received(message) => FrameEvent::Received {
                control: is_control(&message),
                message,
            },
            SessionEvent::Error(error) => FrameEvent::Error(error),
            SessionEvent::Closed { reason } => match reason {
                CloseReason::Client => {
                    let (code, reason) = self
                        .local_close
                        .take()
                        .map_or((None, String::new()), |(code, reason)| (Some(code), reason));
                    FrameEvent::Closed {
                        initiator: CloseInitiator::Client,
                        code,
                        reason,
                    }
                }
                CloseReason::Server { code, reason } => FrameEvent::Closed {
                    initiator: CloseInitiator::Server,
                    code,
                    reason,
                },
                CloseReason::Lost => FrameEvent::Closed {
                    initiator: CloseInitiator::Lost,
                    code: None,
                    reason: String::new(),
                },
                CloseReason::Refused { status } => FrameEvent::Closed {
                    initiator: CloseInitiator::Refused,
                    code: Some(status),
                    reason: String::new(),
                },
            },
        })
    }
}

#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "frames_settings_tests.rs"]
mod settings_tests;
