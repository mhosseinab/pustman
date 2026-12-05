//! The SSE connection settings (REQ-SSE-03): whether a dropped stream reconnects. The
//! Settings tab edits the request's `RequestSettings::sse_reconnect`; the send pipeline
//! turns it into the engine's [`ReconnectPolicy`].

use http_engine::event_source::ReconnectPolicy;
use serde::{Deserialize, Serialize};

/// Per-request SSE settings. Reconnect is off unless the user turns it on, because a
/// reconnect repeats the request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SseSettings {
    pub reconnect: bool,
}

impl SseSettings {
    /// The engine's reconnect policy for these settings.
    pub fn reconnect_policy(&self) -> ReconnectPolicy {
        ReconnectPolicy {
            enabled: self.reconnect,
            ..ReconnectPolicy::default()
        }
    }
}

#[cfg(test)]
#[path = "sse_settings_tests.rs"]
mod tests;
