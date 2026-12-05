//! Why a WebSocket handshake failed, phrased for the user (REQ-WS-02): a refused upgrade
//! keeps the server's status, headers and the start of its body; TLS, DNS and connect
//! failures reuse the HTTP engine's [`TransportError`] wording and suggested fixes.

use std::fmt;

use api_model::SessionError;
use http_engine::TransportError;
use tokio_tungstenite::tungstenite;

/// How many bytes of a refusal body are kept and shown.
pub const BODY_PREFIX_LIMIT: usize = 1024;

/// A failed handshake.
pub enum HandshakeError {
    /// The server answered the upgrade with something other than `101`.
    UpgradeRefused {
        status: u16,
        headers: Vec<(String, String)>,
        /// The first [`BODY_PREFIX_LIMIT`] bytes of the body that arrived with the headers.
        body_prefix: String,
    },
    /// Dialing, TLS, a timeout or a malformed answer.
    Transport(TransportError),
}

// Headers and body can carry server-issued secrets (cookies, tokens): Debug shows sizes.
impl fmt::Debug for HandshakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HandshakeError::UpgradeRefused {
                status,
                headers,
                body_prefix,
            } => f
                .debug_struct("UpgradeRefused")
                .field("status", status)
                .field("headers", &headers.len())
                .field("body_prefix", &body_prefix.len())
                .finish(),
            HandshakeError::Transport(error) => f.debug_tuple("Transport").field(error).finish(),
        }
    }
}

impl From<TransportError> for HandshakeError {
    fn from(error: TransportError) -> Self {
        HandshakeError::Transport(error)
    }
}

impl HandshakeError {
    /// The error event shown to the user: what happened and what to do about it. It can
    /// quote server text; whoever stores it redacts it like every session event.
    pub fn session_error(&self) -> SessionError {
        let message = match self {
            HandshakeError::UpgradeRefused {
                status,
                body_prefix,
                ..
            } => {
                let mut message =
                    format!("The server refused the WebSocket upgrade with HTTP {status}.");
                let body = body_prefix.trim();
                if !body.is_empty() {
                    message.push_str(" Response body: ");
                    message.push_str(body);
                }
                message.push_str(" Check the URL, auth and headers the server expects.");
                message
            }
            HandshakeError::Transport(error) => {
                format!("{} {}", error.user_message(), error.suggested_fix())
            }
        };
        SessionError { message }
    }
}

/// Map tungstenite's handshake error onto [`HandshakeError`].
pub fn handshake_failure(error: tungstenite::Error) -> HandshakeError {
    match error {
        tungstenite::Error::Http(response) => {
            let body = response.body().as_deref().unwrap_or_default();
            let prefix = body.get(..BODY_PREFIX_LIMIT).unwrap_or(body);
            HandshakeError::UpgradeRefused {
                status: response.status().as_u16(),
                headers: response
                    .headers()
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.as_str().to_string(),
                            String::from_utf8_lossy(value.as_bytes()).into_owned(),
                        )
                    })
                    .collect(),
                body_prefix: String::from_utf8_lossy(prefix).into_owned(),
            }
        }
        tungstenite::Error::Tls(_) => tls_failure(None).into(),
        // tokio-rustls reports handshake failures as an `io::Error` wrapping the rustls one.
        tungstenite::Error::Io(io) => {
            match io
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
            {
                Some(rustls_error) => tls_failure(Some(rustls_error)).into(),
                None => closed_during_handshake(),
            }
        }
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
            closed_during_handshake()
        }
        _ => TransportError::Protocol {
            detail: "The server's answer is not a valid WebSocket upgrade.".to_string(),
        }
        .into(),
    }
}

fn closed_during_handshake() -> HandshakeError {
    TransportError::Io {
        detail: "The connection closed during the WebSocket handshake.".to_string(),
    }
    .into()
}

/// A static reason: rustls wording can name the requested host, which is resolved text
/// that may carry a secret.
fn tls_failure(error: Option<&rustls::Error>) -> TransportError {
    let reason = match error {
        Some(rustls::Error::InvalidCertificate(_)) => "the server's TLS certificate is not trusted",
        _ => "the TLS handshake with the server failed",
    };
    TransportError::Tls {
        reason: reason.to_string(),
    }
}

#[cfg(test)]
#[path = "handshake_tests.rs"]
mod tests;
