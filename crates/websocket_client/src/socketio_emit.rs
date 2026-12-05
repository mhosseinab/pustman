//! Socket.IO emits and listeners (REQ-SIO-02, REQ-SIO-03).
//!
//! - [`SocketIoEmitter::emit`] sends `[event, ...args]` with Text, JSON or Binary arguments
//!   (composed by [`compose`], so validation and its messages match the raw WebSocket path).
//!   With `ack`, the packet carries a fresh ack id: the Sent row shows it, and the server's
//!   reply arrives as a Received row with the same id, which links the two.
//!   Binary arguments go out as a Socket.IO binary event: placeholders in the JSON packet,
//!   then one binary frame per attachment.
//! - [`ListenFilter`] decides which received events the log keeps: every event in
//!   all-events mode, otherwise only those in the listen list. Ack replies and non-event rows
//!   always pass, since they answer something the user did.
//!
//! Nothing here logs an argument.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use api_model::{ProtocolFields, SessionEvent, SessionMessageKind, SocketIoRequest};

use crate::frames::{ComposeError, Composer, compose};
use crate::socketio::{SocketIoHandle, socket_packet};

/// Emits events on an open Socket.IO session, numbering acknowledgements.
#[derive(Clone)]
pub struct SocketIoEmitter {
    handle: SocketIoHandle,
    next_ack_id: Arc<AtomicU64>,
}

impl SocketIoEmitter {
    pub fn new(handle: SocketIoHandle) -> Self {
        Self {
            handle,
            next_ack_id: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Emit `event` with `args` in order. Returns the ack id when `ack` is set; the reply
    /// is the Received row carrying that id.
    ///
    /// # Errors
    ///
    /// An argument that does not compose (invalid JSON, Base64 or hex); nothing is sent then.
    pub fn emit(
        &self,
        event: &str,
        args: &[Composer],
        ack: bool,
    ) -> Result<Option<u64>, ComposeError> {
        let mut values = vec![serde_json::Value::String(event.to_string())];
        let mut attachments = Vec::new();
        for arg in args {
            let message = compose(arg)?;
            let api_model::Payload::Inline(bytes) = &message.payload else {
                continue;
            };
            let value = match message.kind {
                SessionMessageKind::Binary => {
                    let value = serde_json::json!({
                        "_placeholder": true,
                        "num": attachments.len(),
                    });
                    attachments.push(message);
                    value
                }
                // `compose` validated it already.
                SessionMessageKind::Json => {
                    serde_json::from_slice(bytes).map_err(|error| ComposeError::InvalidJson {
                        line: error.line(),
                        column: error.column(),
                    })?
                }
                _ => serde_json::Value::String(String::from_utf8_lossy(bytes).into_owned()),
            };
            values.push(value);
        }
        let ack_id = ack.then(|| self.next_ack_id.fetch_add(1, Ordering::Relaxed));
        let data = format!(
            "{}{}",
            ack_id.map(|id| id.to_string()).unwrap_or_default(),
            serde_json::Value::Array(values)
        );
        let namespace = self.handle.namespace();
        let packet = if attachments.is_empty() {
            socket_packet('2', namespace, &data)
        } else {
            // A binary event puts `<attachments>-` between the packet type and namespace.
            let packet = socket_packet('5', namespace, &data);
            format!(
                "45{}-{}",
                attachments.len(),
                packet.get(2..).unwrap_or_default()
            )
        };
        self.handle.send_packet(packet);
        for attachment in attachments {
            self.handle.session.send(attachment);
        }
        Ok(ack_id)
    }
}

/// Which received events reach the log (REQ-SIO-03).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListenFilter {
    pub all_events: bool,
    pub listen: Vec<String>,
}

impl ListenFilter {
    pub fn from_request(request: &SocketIoRequest) -> Self {
        Self {
            all_events: request.all_events,
            listen: request
                .listen
                .iter()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect(),
        }
    }

    /// Whether `event` belongs in the log.
    pub fn accepts(&self, event: &SessionEvent) -> bool {
        let SessionEvent::Received(message) = event else {
            return true;
        };
        match &message.fields {
            ProtocolFields::SocketIo { event, .. } if !event.is_empty() => {
                self.all_events || self.listen.iter().any(|name| name == event)
            }
            _ => true,
        }
    }
}

#[cfg(test)]
#[path = "socketio_emit_tests.rs"]
mod tests;
