//! One draft path for every request kind: a tab's unsaved draft is what its
//! editor's [`workspace::Item::serialize_draft`] writes, and it comes back after a
//! restart through the kind factory of its [`Request`] variant. Each editor keeps its
//! own wrapper (`graphql_draft`, `websocket_draft`, `socketio_draft`, `grpc_draft`, or
//! the bare/`HTTP_DRAFT_FIELD` HTTP document); this module only keys them by variant so
//! a caller opens, restores and reads back any kind through one door.
//!
//! A draft is the request model and nothing else: variable *values* live in the scopes
//! (and secret ones in the keychain), never in the request, so the draft store holds
//! `{{references}}` only.
//!
//! `Decision:` MQTT has no editor yet ([`Request::Unsupported`]); it has no
//! draft to restore and [`RequestKind::of`] returns [`None`] for it, so it joins this
//! path when its editor lands.

use std::sync::Arc;

use api_model::Request;
use gpui::{App, AppContext as _, Window};
use workspace::{ItemFactory, ItemHandle};

use crate::RequestEditor;
use crate::graphql_editor::{self, GraphQlEditor};
use crate::grpc_editor::{self, GrpcEditor};
use crate::open_item::RequestKind;
use crate::socketio_editor::{self, SocketIoEditor};
use crate::websocket_editor::{self, WebSocketEditor};

/// Every kind with a restorable draft, in the order a stored draft is offered to them:
/// HTTP first, whose factory never claims another kind's wrapper.
pub const KINDS: [RequestKind; 5] = [
    RequestKind::Http,
    RequestKind::GraphQl,
    RequestKind::WebSocket,
    RequestKind::SocketIo,
    RequestKind::Grpc,
];

/// The factory that rebuilds a `kind` tab from its stored draft.
pub fn kind_factory(kind: RequestKind) -> ItemFactory {
    match kind {
        RequestKind::Http => crate::restore_item_kind(),
        RequestKind::GraphQl => graphql_editor::restore_item_kind(),
        RequestKind::WebSocket => websocket_editor::restore_item_kind(),
        RequestKind::SocketIo => socketio_editor::restore_item_kind(),
        RequestKind::Grpc => grpc_editor::restore_item_kind(),
    }
}

/// One factory over every kind: the first kind that claims a stored draft rebuilds it.
pub fn restore_item_kind() -> ItemFactory {
    let factories: Vec<ItemFactory> = KINDS.into_iter().map(kind_factory).collect();
    Arc::new(move |item_id, draft, window, cx| {
        factories
            .iter()
            .find_map(|factory| factory(item_id, draft.clone(), window, cx))
    })
}

/// A fresh editor tab for `request`, by its variant; [`None`] for a kind with no editor.
pub fn editor_for(
    request: Request,
    window: &mut Window,
    cx: &mut App,
) -> Option<Box<dyn ItemHandle>> {
    Some(match request {
        Request::Http(request) => Box::new(cx.new(|cx| RequestEditor::new(request, window, cx))),
        Request::GraphQl(request) => Box::new(cx.new(|cx| GraphQlEditor::new(request, window, cx))),
        Request::WebSocket(request) => {
            Box::new(cx.new(|cx| WebSocketEditor::new(request, window, cx)))
        }
        Request::SocketIo(request) => {
            Box::new(cx.new(|cx| SocketIoEditor::new(request, window, cx)))
        }
        Request::Grpc(request) => Box::new(cx.new(|cx| GrpcEditor::new(request, window, cx))),
        Request::Unsupported(_) => return None,
    })
}

/// The draft an editor tab holds, as its [`Request`] variant; [`None`] for an item that
/// is not a request editor.
pub fn draft_of(item: &dyn ItemHandle, cx: &App) -> Option<Request> {
    let view = item.to_any_view();
    if let Ok(editor) = view.clone().downcast::<RequestEditor>() {
        return Some(Request::Http(editor.read(cx).draft().clone()));
    }
    if let Ok(editor) = view.clone().downcast::<GraphQlEditor>() {
        return Some(Request::GraphQl(editor.read(cx).draft().clone()));
    }
    if let Ok(editor) = view.clone().downcast::<WebSocketEditor>() {
        return Some(Request::WebSocket(editor.read(cx).draft().clone()));
    }
    if let Ok(editor) = view.clone().downcast::<SocketIoEditor>() {
        return Some(Request::SocketIo(editor.read(cx).draft().clone()));
    }
    view.downcast::<GrpcEditor>()
        .ok()
        .map(|editor| Request::Grpc(editor.read(cx).draft().clone()))
}

#[cfg(test)]
#[path = "protocol_drafts_tests.rs"]
mod tests;
