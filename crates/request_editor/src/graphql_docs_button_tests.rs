//! The Explorer's labelled Docs toggle works before any row is selected.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::DOCS_PLACEHOLDER_SELECTOR;
use crate::graphql_docs::DOCS_SELECTOR;
use crate::graphql_editor::GraphQlEditor;
use crate::graphql_explorer::EXPLORER_DOCS_SELECTOR;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");

/// A GraphQL tab; with `fetch` its schema loads, which selects the first field.
fn open_tab(
    cx: &mut TestAppContext,
    fetch: bool,
) -> (Entity<GraphQlEditor>, &mut VisualTestContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES.to_string());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: String::from("https://countries.example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("query {\n  \n}"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    if fetch {
        editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
        cx.run_until_parked();
    }
    draw_window(cx);
    (editor, cx)
}

fn click_docs(cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(EXPLORER_DOCS_SELECTOR)
        .expect("the Docs button is drawn");
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn docs_open(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> bool {
    editor.read_with(cx, |editor, cx| editor.explorer().read(cx).docs_open())
}

#[gpui::test]
fn test_docs_button_is_enabled_with_no_selection(cx: &mut TestAppContext) {
    let (editor, cx) = open_tab(cx, false);
    let selected = editor.read_with(cx, |editor, cx| editor.explorer().read(cx).selected_index());
    assert_eq!(selected, None);
    click_docs(cx);
    assert!(
        docs_open(&editor, cx),
        "a click opens the Docs with nothing selected"
    );
    click_docs(cx);
    assert!(!docs_open(&editor, cx), "and a second click closes them");
}

#[gpui::test]
fn test_opening_docs_with_no_selection_shows_the_placeholder(cx: &mut TestAppContext) {
    let (editor, cx) = open_tab(cx, false);
    let selected = editor.read_with(cx, |editor, cx| editor.explorer().read(cx).selected_index());
    assert_eq!(selected, None);
    assert!(cx.debug_bounds(DOCS_PLACEHOLDER_SELECTOR).is_none());
    click_docs(cx);
    assert!(
        cx.debug_bounds(DOCS_PLACEHOLDER_SELECTOR).is_some(),
        "the open Docs column says how to fill it"
    );
    assert!(cx.debug_bounds(DOCS_SELECTOR).is_none());
}

#[gpui::test]
fn test_open_docs_replace_the_placeholder_once_a_field_is_selected(cx: &mut TestAppContext) {
    let (_editor, cx) = open_tab(cx, true);
    click_docs(cx);
    assert!(cx.debug_bounds(DOCS_SELECTOR).is_some());
    assert!(cx.debug_bounds(DOCS_PLACEHOLDER_SELECTOR).is_none());
}
