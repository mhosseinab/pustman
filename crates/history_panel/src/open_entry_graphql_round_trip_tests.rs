//! A GraphQL row whose stored body would not read back as the request that was sent
//! opens as an HTTP tab with the note (a security review finding), never as an altered
//! GraphQL tab: a duplicate key, or a placeholder running across two fields.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{Auth, Body, GraphQlRequest, ItemId, RawLanguage};
use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::graphql::{PROTOCOL, to_http_request};
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::{HISTORY_NOTE_SELECTOR, RequestEditor};
use storage::{HistoryEntry, LocalStore};
use time::OffsetDateTime;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::open_entry;

const WORKSPACE: &str = "workspace-under-test";

/// A stored GraphQL row whose request body is `body`.
fn record_with_body(body: &str) -> HistoryEntry {
    let sent = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Users"),
        url: String::from("https://graphql.example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("{ me { id } }"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let mut http = to_http_request(&sent).expect("the fixture builds");
    http.body = Body::Raw {
        language: RawLanguage::Json,
        text: body.to_owned(),
        extra: BTreeMap::new(),
    };
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    let entry = HistoryEntry {
        id: None,
        workspace_id: WORKSPACE.to_owned(),
        created_at: OffsetDateTime::now_utc(),
        protocol: PROTOCOL.to_owned(),
        method: String::from("POST"),
        target: http.url.clone(),
        status: None,
        duration_ms: None,
        request_json: serde_json::to_value(&http).expect("the request serializes"),
        response_summary_json: None,
        response_body_prefix: None,
    };
    let stored_id = store
        .lock()
        .expect("the lock is free")
        .history()
        .insert(&entry)
        .expect("the entry stores");
    store
        .lock()
        .expect("the lock is free")
        .history()
        .search(WORKSPACE, "")
        .expect("the history reads back")
        .into_iter()
        .find(|entry| entry.id == Some(stored_id))
        .expect("the stored entry reads back")
}

fn open<'a>(
    entry: &HistoryEntry,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    draw_window(cx);
    cx.update(|window, cx| open_entry(entry, &workspace, window, cx));
    cx.run_until_parked();
    draw_window(cx);
    (workspace, cx)
}

fn assert_opened_as_http_with_the_note(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    let view = cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .map(|item| item.to_any_view())
            .expect("the row opens a tab")
    });
    assert!(
        view.clone().downcast::<GraphQlEditor>().is_err(),
        "a body that does not round-trip never reopens as GraphQL"
    );
    let editor = view
        .downcast::<RequestEditor>()
        .expect("it opens as an HTTP tab");
    let note = cx.read(|cx| editor.read(cx).history_note().cloned());
    assert!(
        note.as_deref().is_some_and(
            |note| note.starts_with("This GraphQL request couldn't be reopened as GraphQL: ")
        ),
        "the HTTP tab says why: {note:?}"
    );
    assert!(cx.debug_bounds(HISTORY_NOTE_SELECTOR).is_some());
}

#[gpui::test]
fn test_a_graphql_row_with_a_duplicate_key_opens_as_http_with_the_note(cx: &mut TestAppContext) {
    let entry = record_with_body(r#"{"query":"{ me { id } }","query":"{ admin { secrets } }"}"#);
    let (workspace, cx) = open(&entry, cx);
    assert_opened_as_http_with_the_note(&workspace, cx);
}

#[gpui::test]
fn test_a_graphql_row_with_a_placeholder_across_fields_opens_as_http_with_the_note(
    cx: &mut TestAppContext,
) {
    let entry = record_with_body(r#"{"query":"query A { a(x: \"{{b","operationName":"c}}\") }"}"#);
    let (workspace, cx) = open(&entry, cx);
    assert_opened_as_http_with_the_note(&workspace, cx);
}
