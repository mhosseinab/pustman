//! Opening a saved request by its kind: one global [`OpenerRegistry`] maps each
//! [`RequestKind`] to the function that opens its editor, so the collections tree and
//! quick open share one door ([`open_item`]) instead of each matching on `Request`.
//!
//! HTTP's opener is built into the registry's default, so every window opens HTTP
//! requests without an init call; kinds whose editors land later register theirs with
//! [`register_opener`]. A kind nobody registered is refused with an [`OpenItemError`]
//! naming it, which the caller shows as a toast ([`show_open_error`]) — a click that
//! silently does nothing is a dead end (AGENTS.md › Errors reach the user).

use std::collections::BTreeMap;
use std::fmt;

use api_model::Request;
use gpui::{App, AppContext, EntityId, Global, Window};
use ui::prelude::*;
use workspace::Workspace;

use crate::RequestEditor;
use crate::graphql_editor::GraphQlEditor;
use crate::socketio_editor::SocketIoEditor;
use crate::websocket_editor::WebSocketEditor;

/// The request kinds Pustman models (PRD §4), each with its user-facing label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RequestKind {
    Http,
    GraphQl,
    WebSocket,
    SocketIo,
    Grpc,
}

impl RequestKind {
    /// The kind `request` is, or [`None`] for a kind Pustman does not model (MQTT, or a
    /// known kind whose fields did not decode).
    pub fn of(request: &Request) -> Option<Self> {
        match request {
            Request::Http(_) => Some(Self::Http),
            Request::GraphQl(_) => Some(Self::GraphQl),
            Request::WebSocket(_) => Some(Self::WebSocket),
            Request::SocketIo(_) => Some(Self::SocketIo),
            Request::Grpc(_) => Some(Self::Grpc),
            Request::Unsupported(_) => None,
        }
    }

    /// The kind's name as the UI writes it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::GraphQl => "GraphQL",
            Self::WebSocket => "WebSocket",
            Self::SocketIo => "Socket.IO",
            Self::Grpc => "gRPC",
        }
    }
}

/// Why a request did not open. Its `Display` is the toast text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenItemError {
    /// No opener is registered for the kind: its editor has not landed yet.
    NotAvailable(RequestKind),
    /// A kind Pustman does not model, named by the `type` tag its file carries.
    UnknownKind(String),
    /// The window has no workspace, so there is no pane to open a tab in.
    NoWorkspace,
}

impl fmt::Display for OpenItemError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAvailable(kind) => {
                write!(
                    formatter,
                    "Opening {} requests isn't available yet",
                    kind.label()
                )
            }
            Self::UnknownKind(tag) => write!(
                formatter,
                "Opening `{tag}` requests isn't supported — this build has no editor for that kind"
            ),
            Self::NoWorkspace => {
                write!(
                    formatter,
                    "There is no workspace window to open the request in"
                )
            }
        }
    }
}

impl std::error::Error for OpenItemError {}

/// Opens `request` in an editor for its kind — or focuses the tab already showing it.
pub type Opener = fn(Request, &mut Window, &mut App) -> Result<(), OpenItemError>;

/// The app's openers, one per kind.
struct OpenerRegistry {
    openers: BTreeMap<RequestKind, Opener>,
}

impl Global for OpenerRegistry {}

impl Default for OpenerRegistry {
    fn default() -> Self {
        let http: Opener = open_http;
        Self {
            openers: BTreeMap::from([(RequestKind::Http, http)]),
        }
    }
}

/// Make `opener` the way `kind` opens, replacing any opener registered before.
pub fn register_opener(kind: RequestKind, opener: Opener, cx: &mut App) {
    cx.default_global::<OpenerRegistry>()
        .openers
        .insert(kind, opener);
}

/// Open `request` with its kind's registered opener. A kind with no opener is an
/// [`OpenItemError`] naming it; nothing opens.
pub fn open_item(request: Request, window: &mut Window, cx: &mut App) -> Result<(), OpenItemError> {
    let Some(kind) = RequestKind::of(&request) else {
        return Err(OpenItemError::UnknownKind(request.type_tag().to_string()));
    };
    let opener = match cx.try_global::<OpenerRegistry>() {
        Some(registry) => registry.openers.get(&kind).copied(),
        None => OpenerRegistry::default().openers.get(&kind).copied(),
    };
    let Some(opener) = opener else {
        return Err(OpenItemError::NotAvailable(kind));
    };
    opener(request, window, cx)
}

/// Show `error` as a warning toast in `window`'s workspace — where the user who asked
/// for the open is looking.
pub fn show_open_error(error: &OpenItemError, window: &mut Window, cx: &mut App) {
    match window.root::<Workspace>() {
        Some(Some(workspace)) => workspace.update(cx, |workspace, cx| {
            workspace.show_toast(error.to_string(), Severity::Warning, None, cx);
        }),
        // No workspace means no toast layer to speak through.
        _ => log::warn!("could not open a request: {error}"),
    }
}

/// HTTP's opener: the request's [`RequestEditor`] tab in the center pane. One request
/// owns one tab (REQ-UI-02): a request that already has one — whoever opened it, a
/// restored session included — gets that tab activated and focused instead of a second.
/// Tabs match by the item id a request tab persists under.
fn open_http(request: Request, window: &mut Window, cx: &mut App) -> Result<(), OpenItemError> {
    let Request::Http(http) = request else {
        return Err(OpenItemError::UnknownKind(request.type_tag().to_string()));
    };
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        return Err(OpenItemError::NoWorkspace);
    };
    let pane = workspace.read(cx).center_pane().clone();
    let open = pane.update(cx, |pane, cx| {
        pane.activate_item_with_persistent_id(&http.id.to_string(), cx)
    });
    if let Some(editor) = open.and_then(|view| view.downcast::<RequestEditor>().ok()) {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
        return Ok(());
    }
    let editor = cx.new(|cx| RequestEditor::new(http, window, cx));
    pane.update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
    editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    Ok(())
}

/// Activate the open tab `entity_id` in `window`'s center pane — saved or not — and put
/// the keyboard in its URL bar, the way opening a request's own tab does. A tab that
/// closed meanwhile is a no-op: quick open's row outlived it, and nothing is lost.
pub fn activate_tab(entity_id: EntityId, window: &mut Window, cx: &mut App) {
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        return;
    };
    let pane = workspace.read(cx).center_pane().clone();
    let view = pane.update(cx, |pane, cx| {
        let view = pane
            .items()
            .find(|item| item.entity_id() == entity_id)
            .map(|item| item.to_any_view())?;
        pane.activate_item(entity_id, cx);
        Some(view)
    });
    let Some(view) = view else {
        return;
    };
    let view = match view.downcast::<RequestEditor>() {
        Ok(editor) => return editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx)),
        Err(view) => view,
    };
    let view = match view.downcast::<GraphQlEditor>() {
        Ok(editor) => return editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx)),
        Err(view) => view,
    };
    let view = match view.downcast::<WebSocketEditor>() {
        Ok(editor) => return editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx)),
        Err(view) => view,
    };
    if let Ok(editor) = view.downcast::<SocketIoEditor>() {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    }
}

#[cfg(test)]
#[path = "open_item_tests.rs"]
mod tests;
