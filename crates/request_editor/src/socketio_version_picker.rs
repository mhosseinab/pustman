//! The Socket.IO protocol revision a request speaks: a segmented v2 / v3 / v4
//! picker on the Handshake tab. The choice lives in the request's preserved settings map
//! (`SocketIoRequest::extra`, key [`VERSION_KEY`]) so `.socketio.json` keeps it without a
//! new model field; a file written before the picker existed has no key and loads as v4.
//! Controls the chosen revision cannot send are disabled with a reason, not hidden.

use api_model::SocketIoRequest;
use gpui::{AppContext as _, Context, Entity, SharedString};
use ui::prelude::*;
use websocket_client::socketio_version::SocketIoVersion;

/// The `.socketio.json` key holding the revision: `"v2"`, `"v3"` or `"v4"`.
pub const VERSION_KEY: &str = "socketioVersion";

/// The picker's segments, in order.
const VERSIONS: [SocketIoVersion; 3] = [
    SocketIoVersion::V2,
    SocketIoVersion::V3,
    SocketIoVersion::V4,
];

fn key_of(version: SocketIoVersion) -> &'static str {
    match version {
        SocketIoVersion::V2 => "v2",
        SocketIoVersion::V3 => "v3",
        SocketIoVersion::V4 => "v4",
    }
}

/// The revision `request` is saved with; a missing or unknown value is v4, the default.
pub fn version_of(request: &SocketIoRequest) -> SocketIoVersion {
    match request
        .extra
        .get(VERSION_KEY)
        .and_then(|value| value.as_str())
    {
        Some("v2") => SocketIoVersion::V2,
        Some("v3") => SocketIoVersion::V3,
        _ => SocketIoVersion::V4,
    }
}

/// Record `version` on `request`.
pub fn set_version(request: &mut SocketIoRequest, version: SocketIoVersion) {
    request.extra.insert(
        VERSION_KEY.to_string(),
        serde_json::Value::from(key_of(version)),
    );
}

/// Why the handshake auth payload is disabled under `version`, or `None` when it can be
/// sent.
pub fn auth_disabled_reason(version: SocketIoVersion) -> Option<SharedString> {
    if version.carries_auth() {
        return None;
    }
    Some(SharedString::from(format!(
        "{} has no handshake auth field. Pass credentials in a header or the URL query, \
         or switch to v4.",
        version.label()
    )))
}

/// The segment index of `version`.
pub fn index_of(version: SocketIoVersion) -> usize {
    VERSIONS
        .iter()
        .position(|each| *each == version)
        .unwrap_or(VERSIONS.len() - 1)
}

/// The revision at segment `index`.
pub fn version_at(index: usize) -> Option<SocketIoVersion> {
    VERSIONS.get(index).copied()
}

/// The segmented picker, with `version` selected. Its [`TabBarEvent`]s carry the segment
/// index; map it back with [`version_at`].
pub fn new_version_bar<T: 'static>(
    version: SocketIoVersion,
    cx: &mut Context<T>,
) -> Entity<TabBar> {
    cx.new(|cx| {
        let mut bar = TabBar::new(cx).segmented().with_tabs(
            VERSIONS
                .iter()
                .map(|version| {
                    Tab::new(
                        SharedString::from(format!("socketio-version-{}", key_of(*version))),
                        SharedString::new_static(version.label()),
                    )
                })
                .collect(),
        );
        bar.set_selected(index_of(version), cx);
        bar
    })
}

#[cfg(test)]
#[path = "socketio_version_picker_tests.rs"]
mod tests;
