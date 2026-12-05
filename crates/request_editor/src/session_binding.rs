//! What a WebSocket or Socket.IO tab knows of the workspace it belongs to: the
//! HTTP and GraphQL tabs' binding, held once for both session editors. The scope wire
//! (`pustman::scope_wiring`) binds a session tab by the same rules as an HTTP tab —
//! fresh, saved request, History row (`HistoryOrigin`), restore key (`restore_binding`)
//! or the user's Connect (`workspace_connect`) — and gives it the same scopes, keychain
//! and installation key.
//!
//! The installation key is what a session's History row records, so History reopens it
//! bound to the folder it was sent from. Binding never connects a socket: only the
//! user's Connect on the URL row does.
//!
//! `Decision:` a session tab's restored draft is always wrapped (`websocket_draft` or
//! `socketio_draft`), with its restore key and kept-unbound reason beside it like a
//! GraphQL tab's; no earlier build saved session drafts, so there is no bare form to read.

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::restore_binding;
use crate::workspace_connect::{KeptUnbound, WorkspaceConnect};
use crate::{HistoryOrigin, OpenedFromHistory};

/// One session tab's workspace binding (module docs).
#[derive(Default)]
pub struct SessionBinding {
    installation_key: Option<String>,
    restore_binding: Option<String>,
    workspace_connect: WorkspaceConnect,
    kept_unbound: Option<KeptUnbound>,
    history_origin: Option<HistoryOrigin>,
    opened_from_history: bool,
}

impl SessionBinding {
    /// The binding of a tab History opened (`OpenedFromHistory`).
    pub(crate) fn from_history(opened: OpenedFromHistory) -> Self {
        Self {
            history_origin: opened.origin,
            kept_unbound: opened.kept_unbound,
            opened_from_history: true,
            ..Self::default()
        }
    }

    /// The binding a restored tab's draft was saved with.
    fn restored(restore_binding: Option<String>, kept_unbound: Option<KeptUnbound>) -> Self {
        Self {
            restore_binding,
            kept_unbound,
            ..Self::default()
        }
    }

    pub fn history_origin(&self) -> Option<&HistoryOrigin> {
        self.history_origin.as_ref()
    }

    pub fn is_from_history(&self) -> bool {
        self.opened_from_history
    }

    pub fn installation_key(&self) -> Option<&str> {
        self.installation_key.as_deref()
    }

    pub(crate) fn set_installation_key(&mut self, installation_key: Option<String>) {
        self.installation_key = installation_key;
    }

    pub fn restore_binding(&self) -> Option<&str> {
        self.restore_binding.as_deref()
    }

    pub(crate) fn set_restore_binding(&mut self, workspace_key: String) {
        self.restore_binding = Some(workspace_key);
    }

    pub fn kept_unbound(&self) -> Option<KeptUnbound> {
        self.kept_unbound
    }

    pub fn workspace_connect(&self) -> &WorkspaceConnect {
        &self.workspace_connect
    }

    /// Take the wire's word on the tab; whether what it shows changed. The reason it is
    /// kept unbound sticks, as on the HTTP tab.
    pub(crate) fn set_workspace_connect(&mut self, connect: WorkspaceConnect) -> bool {
        let changed = self.workspace_connect != connect;
        if self.kept_unbound.is_none() {
            self.kept_unbound = connect.kept_unbound();
        }
        self.workspace_connect = connect;
        changed
    }

    /// `draft` wrapped under `draft_key` with this binding's restore key and reason.
    pub(crate) fn serialize<T: Serialize>(&self, draft_key: &str, draft: &T) -> Option<String> {
        restore_binding::wrap_marked(
            draft_key,
            draft,
            self.restore_binding.as_deref(),
            self.kept_unbound,
        )
    }
}

/// The request a saved session draft wrapped under `draft_key` holds, and the binding it
/// was saved with; `None` for any other draft.
pub(crate) fn draft_of<T: DeserializeOwned>(
    draft: &str,
    draft_key: &str,
) -> Option<(T, SessionBinding)> {
    let mut fields =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(draft).ok()?;
    let kept_unbound = restore_binding::take_kept_unbound(&mut fields, draft_key);
    let (wrapped, key) = restore_binding::unwrap(&mut fields, draft_key)?;
    let request = serde_json::from_value(wrapped).ok()?;
    Some((request, SessionBinding::restored(key, kept_unbound)))
}
