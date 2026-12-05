//! The Query heading's schema control, the schema cache and the schema-aware completion
//! and hover in the query editor.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, GraphQlRequest, ItemId, SecretValues};
use gpui::{AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext, point};
use http_engine::{FakeTransport, HttpClient};
use storage::LocalStore;
use time::OffsetDateTime;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{SchemaStatus, install_schema_store};
use crate::graphql_editor::GraphQlEditor;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");
const URL: &str = "https://countries.example.test/graphql";

fn graphql_request(query: &str) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: URL.to_string(),
        headers: Vec::new(),
        auth: Auth::None,
        query: query.to_string(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn new_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the store migrates");
    Arc::new(Mutex::new(store))
}

/// A workspace window with a GraphQL tab sending through `transport`, the schema cache
/// in `store`, and the cursor in the query editor.
fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    store: &Arc<Mutex<LocalStore>>,
    query: &str,
) -> (Entity<GraphQlEditor>, &'a mut VisualTestContext) {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        install_schema_store(store.clone(), cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let request = graphql_request(query);
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.update(|window, cx| {
        let query = editor.read(cx).query_input().clone();
        let focus = query.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

fn fetch(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    draw_window(cx);
}

fn loaded_types(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Option<usize> {
    editor.read_with(cx, |editor, _| match editor.schema_status() {
        SchemaStatus::Loaded { type_count, .. } => Some(*type_count),
        _ => None,
    })
}

#[gpui::test]
fn fetch_schema_shows_loaded_state_and_caches(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let store = new_store();
    let (editor, cx) = open_editor(cx, &transport, &store, "");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.schema_status().clone()),
        SchemaStatus::None,
        "a tab with nothing cached starts with no schema"
    );

    fetch(&editor, cx);

    assert_eq!(
        loaded_types(&editor, cx),
        Some(23),
        "the Countries schema loads"
    );
    assert!(
        cx.debug_bounds(super::SCHEMA_STATUS_SELECTOR).is_some(),
        "the status shows on the Query heading"
    );
    let cached = store
        .lock()
        .expect("the store is not poisoned")
        .graphql_schemas()
        .get(URL, &SecretValues::new())
        .expect("the cache reads")
        .expect("the fetched schema is cached under the URL");
    assert_eq!(cached.introspection_json, COUNTRIES);
}

#[gpui::test]
fn cached_schema_loads_without_network(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let store = new_store();
    store
        .lock()
        .expect("the store is not poisoned")
        .graphql_schemas()
        .put(
            URL,
            &SecretValues::new(),
            COUNTRIES,
            OffsetDateTime::now_utc(),
        )
        .expect("the cache writes");

    let (editor, cx) = open_editor(cx, &transport, &store, "");

    assert_eq!(
        loaded_types(&editor, cx),
        Some(23),
        "the cached schema loads on open"
    );
    assert!(
        transport.requests().is_empty(),
        "loading the cached schema sends nothing"
    );
}

#[gpui::test]
fn typing_after_brace_offers_schema_fields(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let store = new_store();
    let (editor, cx) = open_editor(cx, &transport, &store, "");
    fetch(&editor, cx);

    cx.simulate_input("{ c");
    cx.run_until_parked();

    let completion = editor.read_with(cx, |editor, _| editor.query_completion().clone());
    let matches = completion.read_with(cx, |popover, _| popover.matches().to_vec());
    assert!(
        ["continent", "continents", "countries", "country"]
            .iter()
            .all(|field| matches.iter().any(|item| item == field)),
        "the Query fields starting with c are offered: {matches:?}"
    );
    assert!(
        matches.iter().all(|item| item.starts_with('c')),
        "only names starting with the typed c: {matches:?}"
    );

    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    let text = editor.read_with(cx, |editor, cx| editor.query_input().read(cx).text());
    assert!(
        text.starts_with("{ c") && text.len() > "{ c".len(),
        "accepting inserts the field: {text:?}"
    );
}

#[gpui::test]
fn hover_shows_field_doc(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let store = new_store();
    let (editor, cx) = open_editor(cx, &transport, &store, "");
    fetch(&editor, cx);
    cx.simulate_input("{ country");
    cx.simulate_keystrokes("escape");
    draw_window(cx);

    let caret = editor
        .read_with(cx, |editor, cx| {
            editor.query_input().read(cx).caret_bounds()
        })
        .expect("the query area painted its caret");
    let over_name = point(
        caret.left() - gpui::px(4.),
        caret.top() + caret.size.height / 2.,
    );
    cx.simulate_mouse_move(over_name, None, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    let hover = editor
        .read_with(cx, |editor, _| editor.schema_hover().cloned())
        .expect("hovering a field shows its documentation");
    assert!(
        hover.contents.starts_with("country"),
        "the card documents the hovered field: {:?}",
        hover.contents
    );
    assert!(
        cx.debug_bounds(super::SCHEMA_HOVER_SELECTOR).is_some(),
        "the hover card is drawn"
    );
}

#[gpui::test]
fn fetch_error_shows_inline_message(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "not a schema");
    let store = new_store();
    let (editor, cx) = open_editor(cx, &transport, &store, "");

    fetch(&editor, cx);

    let status = editor.read_with(cx, |editor, _| editor.schema_status().clone());
    let SchemaStatus::Failed(message) = status else {
        panic!("a failed fetch shows its error, got {status:?}");
    };
    assert!(
        message.starts_with("Schema fetch failed: "),
        "the inline message names the failure: {message}"
    );
    assert!(
        cx.debug_bounds(super::SCHEMA_STATUS_SELECTOR).is_some(),
        "the error shows on the Query heading"
    );
    assert!(
        store
            .lock()
            .expect("the store is not poisoned")
            .graphql_schemas()
            .get(URL, &SecretValues::new())
            .expect("the cache reads")
            .is_none(),
        "a failed fetch caches nothing"
    );
}

#[gpui::test]
fn fetching_schema_does_not_cancel_an_in_flight_send(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_secs(2), 200, r#"{"data":{"country":null}}"#);
    transport.push_response(Duration::ZERO, 200, COUNTRIES);
    let store = new_store();
    let (editor, cx) = open_editor(cx, &transport, &store, "{ country(code: \"EE\") { name } }");

    editor.update(cx, |editor, cx| editor.start_send(cx));
    cx.run_until_parked();
    assert!(editor.read_with(cx, |editor, _| editor.is_sending()));

    fetch(&editor, cx);
    assert_eq!(loaded_types(&editor, cx), Some(23), "the schema loads");
    assert!(
        editor.read_with(cx, |editor, _| editor.is_sending()),
        "the send is still in flight after the schema fetch"
    );

    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(transport.dropped(), 0, "neither request was cancelled");
    assert!(
        editor.read_with(cx, |editor, cx| editor
            .response_view()
            .read(cx)
            .response()
            .is_some()),
        "the send's response arrived"
    );
}
