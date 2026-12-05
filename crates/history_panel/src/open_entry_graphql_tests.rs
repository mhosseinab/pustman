//! A GraphQL send reopens from History as the GraphQL tab it was sent from:
//! History keeps the HTTP request `http_engine::graphql::to_http_request` built, so the
//! open path reads the query, variables and operation name back out of its body. A body
//! that cannot be read back opens as an HTTP tab that says why — never silently.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{Auth, Body, GraphQlRequest, ItemId, KeyValue, RawLanguage};
use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::graphql::{PROTOCOL, to_http_request};
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::{HISTORY_NOTE_SELECTOR, RequestEditor};
use serde_json::json;
use storage::{HistoryEntry, LocalStore};
use time::OffsetDateTime;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::open_entry;

const WORKSPACE: &str = "workspace-under-test";

/// `response_viewer::graphql_errors::GRAPHQL_ERRORS_SELECTOR`: this crate does not
/// depend on `response_viewer`, and the selector is the panel's public test hook.
const GRAPHQL_ERRORS_SELECTOR: &str = "graphql-errors-panel";

/// The GraphQL request as its tab held it when it was sent (fixtures obviously fake).
fn sent_request() -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("User by id"),
        url: String::from("https://{{host}}/graphql"),
        headers: vec![KeyValue {
            key: String::from("X-Trace"),
            value: Some(String::from("{{trace}}")),
            description: None,
            enabled: true,
            extra: BTreeMap::new(),
        }],
        auth: Auth::Bearer {
            token: Some(String::from("{{token}}")),
            extra: BTreeMap::new(),
        },
        query: String::from(
            "query User($id: ID!) { user(id: $id) { name } }\nquery Me { me { id } }",
        ),
        variables: String::from("{ \"id\": {{userId}} }"),
        operation_name: Some(String::from("User")),
        settings: None,
        extra: BTreeMap::new(),
    }
}

/// Store a GraphQL row whose request document is `request_json`, with an `errors[]`
/// response, and read it back through the store.
fn record(request_json: serde_json::Value) -> HistoryEntry {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    let entry = HistoryEntry {
        id: None,
        workspace_id: WORKSPACE.to_owned(),
        created_at: OffsetDateTime::now_utc(),
        protocol: PROTOCOL.to_owned(),
        method: String::from("POST"),
        target: String::from("https://{{host}}/graphql"),
        status: Some(200),
        duration_ms: Some(80),
        request_json,
        response_summary_json: Some(json!({
            "status": 200,
            "timings": { "total_ms": 80 },
            "headers": [{ "name": "content-type", "value": "application/json" }],
        })),
        response_body_prefix: Some(
            br#"{"data":null,"errors":[{"message":"Cannot query field \"nope\""}]}"#.to_vec(),
        ),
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

/// The request document `http_engine` records for a GraphQL send of `request`.
fn recorded_document(request: &GraphQlRequest) -> serde_json::Value {
    let http = to_http_request(request).expect("the fixture's variables are JSON");
    serde_json::to_value(http).expect("the request serializes")
}

fn open_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    draw_window(cx);
    (workspace, cx)
}

fn open(entry: &HistoryEntry, workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| open_entry(entry, workspace, window, cx));
    cx.run_until_parked();
    draw_window(cx);
}

fn active_item<T: 'static>(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<T>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .map(|item| item.to_any_view())
            .and_then(|view| view.downcast::<T>().ok())
    })
}

#[gpui::test]
fn test_a_graphql_row_reopens_as_a_graphql_tab_with_what_was_sent(cx: &mut TestAppContext) {
    let (workspace, cx) = open_window(cx);
    let sent = sent_request();
    let entry = record(recorded_document(&sent));

    open(&entry, &workspace, cx);

    let editor = active_item::<GraphQlEditor>(&workspace, cx)
        .expect("a GraphQL row opens as a GraphQL tab, not an HTTP one");
    let draft = cx.read(|cx| editor.read(cx).draft().clone());
    assert_eq!(draft.query, sent.query, "the query comes back as sent");
    assert_eq!(
        draft.variables, sent.variables,
        "the variables come back as typed, placeholder and all"
    );
    assert_eq!(draft.operation_name, sent.operation_name);
    assert_eq!(draft.url, sent.url);
    assert_eq!(draft.headers, sent.headers);
    assert_eq!(draft.auth, sent.auth);
    assert_ne!(
        draft.id, sent.id,
        "the tab gets a fresh identity, as an HTTP History tab does"
    );
    assert!(
        cx.debug_bounds(GRAPHQL_ERRORS_SELECTOR).is_some(),
        "the recorded errors[] show in the GraphQL errors panel, as on a fresh send"
    );
}

#[gpui::test]
fn test_a_graphql_row_whose_body_is_cut_short_opens_as_http_and_says_why(cx: &mut TestAppContext) {
    let (workspace, cx) = open_window(cx);
    let mut document = recorded_document(&sent_request());
    document["body"] = serde_json::to_value(Body::Raw {
        language: RawLanguage::Json,
        text: String::from("{\"query\":\"query User($id: ID!) { user(id"),
        extra: BTreeMap::new(),
    })
    .expect("the body serializes");
    let entry = record(document);

    open(&entry, &workspace, cx);

    assert!(active_item::<GraphQlEditor>(&workspace, cx).is_none());
    let editor = active_item::<RequestEditor>(&workspace, cx)
        .expect("an unreadable GraphQL body still opens, as an HTTP tab");
    let note = cx.read(|cx| editor.read(cx).history_note().cloned());
    assert_eq!(
        note.as_deref(),
        Some(
            "This GraphQL request couldn't be reopened as GraphQL: its body is not complete JSON. It opened as an HTTP request instead."
        ),
        "the fallback is never silent"
    );
    assert!(
        cx.debug_bounds(HISTORY_NOTE_SELECTOR).is_some(),
        "the note is on screen in the tab"
    );
}

#[gpui::test]
fn test_a_graphql_row_whose_body_is_not_json_opens_as_http_and_says_why(cx: &mut TestAppContext) {
    let (workspace, cx) = open_window(cx);
    let mut document = recorded_document(&sent_request());
    document["body"] = serde_json::to_value(Body::Raw {
        language: RawLanguage::Text,
        text: String::from("query { me { id } }"),
        extra: BTreeMap::new(),
    })
    .expect("the body serializes");
    let entry = record(document);

    open(&entry, &workspace, cx);

    let editor = active_item::<RequestEditor>(&workspace, cx)
        .expect("an unreadable GraphQL body opens as an HTTP tab");
    let note = cx.read(|cx| editor.read(cx).history_note().cloned());
    assert!(
        note.as_deref().is_some_and(
            |note| note.starts_with("This GraphQL request couldn't be reopened as GraphQL: ")
        ),
        "the HTTP tab says why it is one: {note:?}"
    );
    assert!(cx.debug_bounds(HISTORY_NOTE_SELECTOR).is_some());
}

#[gpui::test]
fn test_an_http_row_opens_with_no_note(cx: &mut TestAppContext) {
    let (workspace, cx) = open_window(cx);
    let mut entry = record(recorded_document(&sent_request()));
    entry.protocol = String::from("http");

    open(&entry, &workspace, cx);

    let editor =
        active_item::<RequestEditor>(&workspace, cx).expect("an HTTP row opens as an HTTP tab");
    assert_eq!(cx.read(|cx| editor.read(cx).history_note().cloned()), None);
    assert!(cx.debug_bounds(HISTORY_NOTE_SELECTOR).is_none());
}
