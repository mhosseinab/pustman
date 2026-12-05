//! The Socket.IO protocol revisions a session can speak. Every difference between
//! them lives in the one `match` per question below, so the codec in [`crate::socketio`]
//! stays a single implementation:
//!
//! | | V2 | V3 | V4 |
//! | --- | --- | --- | --- |
//! | Engine.IO | 3 | 3 | 4 |
//! | heartbeat | client pings `2`, server pongs `3` | same as V2 | server pings, client pongs |
//! | default namespace | joined automatically | explicit CONNECT | explicit CONNECT |
//! | CONNECT payload | none | none | auth object |
//! | refusal | `ERROR` with a string body | `connect_error` object | `connect_error` object |
//!
//! Event, ack, binary event and binary ack keep the packet types 2, 3, 5 and 6 in all
//! three. Engine.IO 3 prefixes each binary WebSocket frame with the `message` type byte 4;
//! Engine.IO 4 sends attachments as bare binary frames.

use http_engine::TransportError;

/// Which Socket.IO server generation the session talks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SocketIoVersion {
    V2,
    V3,
    #[default]
    V4,
}

/// Who sends the Engine.IO ping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heartbeat {
    /// The client pings every `pingInterval` and closes when no pong arrives within
    /// `pingTimeout` (Engine.IO 3).
    ClientPings,
    /// The server pings and the client answers with a pong (Engine.IO 4).
    ServerPings,
}

impl SocketIoVersion {
    /// The `EIO` query value of the transport URL.
    pub fn engine_io(self) -> &'static str {
        match self {
            Self::V2 | Self::V3 => "3",
            Self::V4 => "4",
        }
    }

    pub fn heartbeat(self) -> Heartbeat {
        match self {
            Self::V2 | Self::V3 => Heartbeat::ClientPings,
            Self::V4 => Heartbeat::ServerPings,
        }
    }

    /// Whether the client sends a CONNECT packet for `namespace`: V2 servers put every
    /// socket in `/` themselves and would answer a second CONNECT with a duplicate join.
    pub fn sends_connect(self, namespace: &str) -> bool {
        !(self == Self::V2 && namespace == "/")
    }

    /// Whether the CONNECT packet can carry an auth object.
    pub fn carries_auth(self) -> bool {
        matches!(self, Self::V4)
    }

    /// The label the refusal row uses: V2 names the packet `ERROR`, later revisions
    /// `connect_error`.
    pub fn refusal_label(self) -> &'static str {
        match self {
            Self::V2 => "error",
            Self::V3 | Self::V4 => "connect_error",
        }
    }

    /// The prefix every binary WebSocket frame carries.
    pub fn binary_frame_prefix(self) -> &'static [u8] {
        match self {
            Self::V2 | Self::V3 => b"\x04",
            Self::V4 => b"",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::V2 => "Socket.IO v2",
            Self::V3 => "Socket.IO v3",
            Self::V4 => "Socket.IO v4",
        }
    }

    /// Refuse an auth payload the protocol cannot carry, rather than dropping it: the
    /// user would otherwise connect unauthenticated without knowing why.
    ///
    /// # Errors
    ///
    /// [`TransportError::Protocol`] naming the version when `auth` is non-empty on V2/V3.
    pub fn check_auth(self, auth: &str) -> Result<(), TransportError> {
        if auth.is_empty() || self.carries_auth() {
            return Ok(());
        }
        Err(TransportError::Protocol {
            detail: format!(
                "{} cannot send an auth payload: the protocol has no field for it. Clear the \
                 auth payload and pass credentials in a header or the URL query, or switch \
                 to Socket.IO v4.",
                self.label()
            ),
        })
    }
}

#[cfg(test)]
#[path = "socketio_version_tests.rs"]
mod tests;
