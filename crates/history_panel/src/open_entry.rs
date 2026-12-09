//! Opening one history entry (PRD REQ-HIST-02): the stored, pre-resolution request —
//! `{{var}}` templates intact — comes back as a request tab, and the recorded response
//! shows in that tab's own response region, the way a fresh send would show it.
//!
//! `Decision:` the open path is a plain pub function, not a `pustman_actions` action
//! (`pustman_actions::history` holds only `Focus`) and not a `HistoryList` method (its
//! rows carry the stored entries already).
//!
//! `Decision:` the response goes into the request tab's embedded response view rather
//! than a second, read-only tab: the separate tab repeated what that region shows and
//! doubled the tabs each open added. History stores a summary: the body is the stored
//! prefix (at most `http_engine::HISTORY_BODY_LIMIT`), and no reason phrase is kept, so
//! the status's standard phrase stands in. A send that failed or was cancelled stored no
//! response, and none is shown.

use std::time::Duration;

use api_model::{HttpRequest, ItemId};
use gpui::{App, Entity, Window};
use http_engine::graphql::{self, GraphQlRestoreError};
use http_engine::{Header, Response, ResponseBody, Timings};
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::grpc_editor::{self, GrpcEditor};
use request_editor::session_history;
use request_editor::socketio_editor::{self, SocketIoEditor};
use request_editor::websocket_editor::{self, WebSocketEditor};
use request_editor::{HistoryOrigin, RequestEditor};
use serde::Deserialize;
use storage::HistoryEntry;
use ui::prelude::*;
use workspace::{Item, Workspace};

/// The one message a failed restore shows. The stored JSON's error text can quote the
/// request it failed on (request content, PRD §7), so it is dropped unread and the user
/// gets this fixed message instead (AGENTS.md — errors reach the user, never only a
/// log).
const OPEN_FAILURE_MESSAGE: &str = "The history entry could not be opened";

/// The one message shown when only the stored response is unreadable: the request tab
/// still opens — the response is secondary — but the failure is never silent.
const SUMMARY_FAILURE_MESSAGE: &str = "The recorded response could not be shown";

/// Open one recorded send in the center pane of `workspace`: one request tab holding the
/// entry's stored request exactly as it was recorded, with the recorded response — when
/// the entry has one — in the tab's response region. A GraphQL send opens as a
/// [`GraphQlEditor`] tab; anything else, and a GraphQL send whose body cannot be read
/// back (with a note saying why), as a [`RequestEditor`] tab.
///
/// Everything is synchronous: the caller holds the stored [`HistoryEntry`] (the list
/// already read it), so there is no database work to run off the foreground and no task
/// whose cancellation would have to be reasoned about.
pub fn open_entry(
    entry: &HistoryEntry,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    open_entry_recorded_in(entry, None, workspace, window, cx);
}

/// [`open_entry`] for an entry recorded in the folder whose installation key is
/// `installation_key` (`None`: none known, as for every row recorded before #334). With a
/// key the tab is built by [`RequestEditor::from_history`], carrying that key and the
/// request id it was recorded under, so the scope wire can tell whether the folder open
/// now is the one it was sent from; without one it binds to whichever folder is open.
pub fn open_entry_recorded_in(
    entry: &HistoryEntry,
    installation_key: Option<&str>,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    // `request_json` is the PRE-resolution request (`http_engine` records it that way),
    // so restoring it is a plain deserialize — the `{{var}}` templates travel through
    // untouched and resolve only when the user sends the tab.
    let (request, recorded_id) =
        match serde_json::from_value::<HttpRequest>(entry.request_json.clone()) {
            // A fresh identity: the recorded one may already name an open tab (the
            // request itself, or this entry opened before), and two tabs with one
            // identity make the workspace's tab save fail. The recorded one goes along
            // as the tab's origin.
            Ok(request) => {
                let recorded_id = request.id;
                (
                    HttpRequest {
                        id: ItemId::new(),
                        ..request
                    },
                    recorded_id,
                )
            }
            Err(_error) => {
                toast(workspace, OPEN_FAILURE_MESSAGE, cx);
                return;
            }
        };
    let response = entry
        .response_summary_json
        .as_ref()
        .and_then(|document| match stored_response(document, entry) {
            Ok(response) => response,
            Err(_error) => {
                toast(workspace, SUMMARY_FAILURE_MESSAGE, cx);
                None
            }
        });

    let origin = installation_key.map(|installation_key| HistoryOrigin {
        installation_key: installation_key.to_owned(),
        recorded_id,
    });
    // The row's protocol travels with it, so a GraphQL send reopens with its errors
    // panel (REQ-GQL-05).
    let protocol = entry.protocol.as_str();

    // A WebSocket or Socket.IO session reopens in its own editor, idle: History
    // never connects a socket for the user. It binds by the HTTP tab's History rule
    //: its recorded folder attaches it, any other is asked about first.
    if protocol == websocket_editor::PROTOCOL {
        let request = session_history::websocket_from_history(request, ItemId::new());
        let editor = cx.new(|cx| match origin {
            Some(origin) => WebSocketEditor::from_history(request, origin, window, cx),
            None => WebSocketEditor::from_unkeyed_history(request, window, cx),
        });
        add_tab(workspace, editor.clone(), cx);
        window.defer(cx, move |window, cx| {
            editor.update(cx, |editor, cx| {
                if editor.workspace_connect().is_offer() {
                    editor.connect_workspace(window, cx);
                }
            });
        });
        return;
    }
    // A gRPC call reopens in the gRPC editor, idle, by the same History rule.
    if protocol == grpc_editor::PROTOCOL {
        let request = grpc_editor::grpc_from_history(request, ItemId::new());
        let editor = cx.new(|cx| match origin {
            Some(origin) => GrpcEditor::from_history(request, origin, window, cx),
            None => GrpcEditor::from_unkeyed_history(request, window, cx),
        });
        add_tab(workspace, editor.clone(), cx);
        window.defer(cx, move |window, cx| {
            editor.update(cx, |editor, cx| {
                if editor.workspace_connect().is_offer() {
                    editor.connect_workspace(window, cx);
                }
            });
        });
        return;
    }
    if protocol == socketio_editor::PROTOCOL {
        let request = session_history::socketio_from_history(request, ItemId::new());
        let editor = cx.new(|cx| match origin {
            Some(origin) => SocketIoEditor::from_history(request, origin, window, cx),
            None => SocketIoEditor::from_unkeyed_history(request, window, cx),
        });
        add_tab(workspace, editor.clone(), cx);
        window.defer(cx, move |window, cx| {
            editor.update(cx, |editor, cx| {
                if editor.workspace_connect().is_offer() {
                    editor.connect_workspace(window, cx);
                }
            });
        });
        return;
    }

    // A GraphQL send reopens as the GraphQL tab it was sent from, its query,
    // variables and operation name read back from the body History kept.
    let mut note = None;
    if protocol == graphql::PROTOCOL {
        match graphql::from_http_request(&request) {
            Ok(request) => {
                let editor = cx.new(|cx| match origin {
                    Some(origin) => GraphQlEditor::from_history(request, origin, window, cx),
                    None => GraphQlEditor::from_unkeyed_history(request, window, cx),
                });
                if let Some(response) = response {
                    editor.update(cx, |editor, cx| {
                        editor.response_view().update(cx, |view, cx| {
                            view.set_response_with_protocol(response, Some(protocol), cx)
                        });
                    });
                }
                add_tab(workspace, editor.clone(), cx);
                // Ask now (`request_editor::workspace_connect`); deferred, as the wire
                // hears of a new editor only once the update that built it finished.
                window.defer(cx, move |window, cx| {
                    editor.update(cx, |editor, cx| {
                        if editor.workspace_connect().is_offer() {
                            editor.connect_workspace(window, cx);
                        }
                    });
                });
                return;
            }
            // Never a silent fallback: the HTTP tab says why it is one.
            Err(reason) => note = Some(graphql_fallback_note(&reason)),
        }
    }

    let editor = cx.new(|cx| match origin {
        Some(origin) => RequestEditor::from_history(request, origin, window, cx),
        // A row with no folder binds to the open folder (`pustman::scope_wiring`).
        None => RequestEditor::from_unkeyed_history(request, window, cx),
    });
    editor.update(cx, |editor, cx| {
        if let Some(note) = note {
            editor.set_history_note(note, cx);
        }
        if let Some(response) = response {
            editor.response_view().update(cx, |view, cx| {
                view.set_response_with_protocol(response, Some(protocol), cx)
            });
        }
    });
    add_tab(workspace, editor.clone(), cx);
    // Ask now (module docs of `request_editor::workspace_connect`); deferred, as the wire
    // hears of a new editor only once the update that built it has finished.
    window.defer(cx, move |window, cx| {
        editor.update(cx, |editor, cx| {
            if editor.workspace_connect().is_offer() {
                editor.connect_workspace(window, cx);
            }
        });
    });
}

/// The note an HTTP tab opened in place of a GraphQL one shows: why its stored body
/// could not be read back (fixed text — it never quotes the body).
pub fn graphql_fallback_note(reason: &GraphQlRestoreError) -> String {
    format!(
        "This GraphQL request couldn't be reopened as GraphQL: {reason}. It opened as an HTTP request instead."
    )
}

/// Put `editor` in the workspace's center pane as a new tab.
fn add_tab<T: Item>(workspace: &Entity<Workspace>, editor: Entity<T>, cx: &mut App) {
    workspace.update(cx, |workspace, cx| {
        workspace
            .center_pane()
            .update(cx, |pane, cx| pane.add_tab_item(editor, cx));
    });
}

/// One fixed message for a failure the user must know about (AGENTS.md — errors reach
/// the user, never only a log).
fn toast(workspace: &Entity<Workspace>, message: &'static str, cx: &mut App) {
    workspace.update(cx, |workspace, cx| {
        workspace.show_toast(message, Severity::Error, None, cx);
    });
}

/// The stored response summary as `http_engine` writes it: the status, the timings
/// under `"timings"` and the (already redacted) headers. A send that failed or was
/// cancelled stores a summary with no status. Unknown fields are ignored.
#[derive(Debug, Deserialize)]
struct StoredSummary {
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    timings: Option<StoredTimings>,
    #[serde(default)]
    headers: Vec<StoredHeader>,
}

/// The stored timings, whole milliseconds each; `null` for a phase never measured.
#[derive(Debug, Default, Deserialize)]
struct StoredTimings {
    #[serde(default)]
    prepare_ms: Option<u64>,
    #[serde(default)]
    dns_ms: Option<u64>,
    #[serde(default)]
    connect_ms: Option<u64>,
    #[serde(default)]
    tls_ms: Option<u64>,
    #[serde(default)]
    first_byte_ms: Option<u64>,
    #[serde(default)]
    download_ms: Option<u64>,
    #[serde(default)]
    total_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct StoredHeader {
    name: String,
    value: String,
}

/// The response the entry recorded, rebuilt from its summary and stored body prefix;
/// [`None`] when the send never got one. A document that does not match the stored
/// shape is an error for the caller to report — the facts are never guessed at.
fn stored_response(
    document: &serde_json::Value,
    entry: &HistoryEntry,
) -> serde_json::Result<Option<Response>> {
    let stored: StoredSummary = serde_json::from_value(document.clone())?;
    let Some(status) = stored.status else {
        return Ok(None);
    };
    let body = entry.response_body_prefix.clone().unwrap_or_default();
    // History keeps no reason phrase, so the status code's standard one stands in.
    let reason = reqwest::StatusCode::from_u16(status)
        .ok()
        .and_then(|code| code.canonical_reason())
        .unwrap_or_default();
    let mut response = Response::new(status, reason, ResponseBody::Bytes(body));
    response.headers = stored
        .headers
        .into_iter()
        .map(|header| Header::new(header.name, header.value))
        .collect();
    let timings = stored.timings.unwrap_or_default();
    let millis = |value: Option<u64>| value.map(Duration::from_millis);
    response.timings = Timings {
        prepare: millis(timings.prepare_ms),
        dns: millis(timings.dns_ms),
        connect: millis(timings.connect_ms),
        tls: millis(timings.tls_ms),
        first_byte: millis(timings.first_byte_ms),
        download: millis(timings.download_ms),
        total: millis(timings.total_ms),
    };
    Ok(Some(response))
}

#[cfg(test)]
#[path = "open_entry_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "open_entry_identity_tests.rs"]
mod identity_tests;

#[cfg(test)]
#[path = "open_entry_graphql_tests.rs"]
mod graphql_tests;

#[cfg(test)]
#[path = "open_entry_graphql_round_trip_tests.rs"]
mod graphql_round_trip_tests;

#[cfg(test)]
#[path = "open_entry_session_tests.rs"]
mod session_tests;
