//! The schema follows the URL: a fetch that lands after the URL changed
//! never shows for the new URL, a URL edit without a cached schema keeps the shown one
//! (and says it is another URL's), and closing the tab cancels the fetch.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use storage::LocalStore;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use crate::graphql_editor::GraphQlEditor;
use crate::graphql_schema_bar::{SchemaStatus, install_schema_store};
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");
const URL_A: &str = "https://a.example.test/graphql";
const URL_B: &str = "https://b.example.test/graphql";

fn request() -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: URL_A.to_string(),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::new(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
) -> (
    Entity<Workspace>,
    Entity<GraphQlEditor>,
    &'a mut VisualTestContext,
) {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the store migrates");
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        install_schema_store(Arc::new(Mutex::new(store)), cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request(), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    draw_window(cx);
    (workspace, editor, cx)
}

fn set_url(editor: &Entity<GraphQlEditor>, url: &str, cx: &mut VisualTestContext) {
    let bar = editor.read_with(cx, |editor, _| editor.url_bar().clone());
    let input = cx.read(|cx| bar.read(cx).url_input().clone());
    cx.update(|_window, cx| input.update(cx, |input, cx| input.set_text(url, cx)));
    cx.run_until_parked();
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.draft().url.clone()),
        url
    );
}

fn fetch(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
}

#[gpui::test]
fn a_fetch_that_lands_after_the_url_changed_is_not_shown_for_the_new_url(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_secs(2), 200, COUNTRIES);
    let (_workspace, editor, cx) = open_editor(cx, &transport);

    fetch(&editor, cx);
    cx.run_until_parked();
    set_url(&editor, URL_B, cx);
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();

    assert!(
        editor.read_with(cx, |editor, _| editor.schema().is_none()),
        "A's schema is not shown on B"
    );
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.schema_status().clone()),
        SchemaStatus::None
    );

    // Back on A, A's answer was cached and loads without the network.
    set_url(&editor, URL_A, cx);
    assert!(
        matches!(
            editor.read_with(cx, |editor, _| editor.schema_status().clone()),
            SchemaStatus::Loaded { .. }
        ),
        "the fetch was cached under A"
    );
    assert_eq!(transport.requests().len(), 1);
}

#[gpui::test]
fn editing_the_url_keeps_the_schema_until_a_cache_hit_or_fetch_replaces_it(
    cx: &mut TestAppContext,
) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (_workspace, editor, cx) = open_editor(cx, &transport);
    fetch(&editor, cx);
    cx.run_until_parked();
    assert!(!editor.read_with(cx, |editor, _| editor.schema_is_for_another_url()));

    set_url(&editor, URL_B, cx);

    assert!(
        editor.read_with(cx, |editor, _| editor.schema().is_some()),
        "a URL edit with nothing cached keeps the schema"
    );
    assert!(
        editor.read_with(cx, |editor, _| editor.schema_is_for_another_url()),
        "the status says the schema is another URL's"
    );

    set_url(&editor, URL_A, cx);
    assert!(
        !editor.read_with(cx, |editor, _| editor.schema_is_for_another_url()),
        "back on its URL the schema is current again"
    );
}

#[gpui::test]
fn closing_the_tab_cancels_the_schema_fetch(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_secs(5), 200, COUNTRIES);
    let (workspace, editor, cx) = open_editor(cx, &transport);
    fetch(&editor, cx);
    cx.run_until_parked();
    assert!(editor.read_with(cx, |editor, _| editor.is_fetching_schema()));

    let pane = workspace.read_with(cx, |workspace, _| workspace.center_pane().clone());
    let editor_id = editor.entity_id();
    cx.update(|_window, cx| pane.update(cx, |pane, cx| pane.close_tab(editor_id, cx)));
    let weak = editor.downgrade();
    drop(editor);
    cx.update(|_window, _cx| {});
    cx.run_until_parked();
    assert!(weak.upgrade().is_none(), "the closed tab is released");

    assert_eq!(transport.dropped(), 1, "the schema request was cancelled");
}
