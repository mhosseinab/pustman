//! The Explorer's foldable root sections and its Docs toggle.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{EXPLORER_DOCS_SELECTOR, ExplorerRow};
use crate::graphql_docs::DOCS_SELECTOR;
use crate::graphql_editor::GraphQlEditor;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");

/// The countries schema with a two-field Mutation root.
fn countries_with_mutation() -> String {
    let mut document: serde_json::Value =
        serde_json::from_slice(COUNTRIES.as_bytes()).expect("fixture parses");
    let schema = &mut document["data"]["__schema"];
    schema["mutationType"] = serde_json::json!({ "name": "Mutation" });
    let object = |name: &str| serde_json::json!({ "kind": "OBJECT", "name": name, "ofType": null });
    let field = |name: &str, ty: &str| {
        serde_json::json!({
            "name": name, "description": null, "args": [], "type": object(ty),
            "isDeprecated": false, "deprecationReason": null
        })
    };
    let mutation = serde_json::json!({
        "kind": "OBJECT", "name": "Mutation", "description": null,
        "fields": [field("renameCountry", "Country"), field("archiveLanguage", "Language")],
        "inputFields": null, "interfaces": [], "enumValues": null, "possibleTypes": null
    });
    schema["types"]
        .as_array_mut()
        .expect("types")
        .push(mutation);
    document.to_string()
}

fn request(id: ItemId) -> GraphQlRequest {
    GraphQlRequest {
        id,
        name: String::from("Countries"),
        url: String::from("https://countries.example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("query {\n  \n}"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn open_tab(
    workspace: &Entity<Workspace>,
    id: ItemId,
    cx: &mut VisualTestContext,
) -> Entity<GraphQlEditor> {
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request(id), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    draw_window(cx);
    editor
}

fn open_with_schema(
    cx: &mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<GraphQlEditor>,
    &mut VisualTestContext,
) {
    let transport = FakeTransport::with_response(cx.executor(), 200, countries_with_mutation());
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
    let editor = open_tab(&workspace, ItemId::new(), cx);
    (workspace, editor, cx)
}

fn labels(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |editor, cx| {
        editor
            .explorer()
            .read(cx)
            .rows()
            .iter()
            .map(ExplorerRow::label)
            .collect()
    })
}

fn row_index(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, label: &str) -> usize {
    let rows = labels(editor, cx);
    rows.iter()
        .position(|row| row == label)
        .unwrap_or_else(|| panic!("no row {label:?} in {rows:?}"))
}

fn selected_label(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Option<String> {
    editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        let index = explorer.selected_index()?;
        explorer.rows().get(index).map(ExplorerRow::label)
    })
}

fn press(cx: &mut VisualTestContext, key: &str) {
    press_key(cx, key);
    cx.run_until_parked();
    draw_window(cx);
}

/// Focus the tree and move the selection to the row labelled `label` with `key`.
fn select(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, label: &str, key: &str) {
    cx.update(|window, cx| {
        let focus = editor.read(cx).explorer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    for _ in 0..40 {
        if selected_label(editor, cx).as_deref() == Some(label) {
            return;
        }
        press(cx, key);
    }
    panic!("no row {label:?} in {:?}", labels(editor, cx));
}

fn click(cx: &mut VisualTestContext, selector: String) {
    let selector: &'static str = selector.leak();
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn docs_drawn(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(DOCS_SELECTOR).is_some()
}

fn docs_title(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Option<String> {
    editor.read_with(cx, |editor, cx| {
        editor.explorer().read(cx).docs().read(cx).title()
    })
}

fn section_label(
    editor: &Entity<GraphQlEditor>,
    cx: &mut VisualTestContext,
    index: usize,
) -> String {
    editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        let row = explorer.rows().get(index).expect("a row");
        explorer.row_accessible_label(row).to_string()
    })
}

#[gpui::test]
fn test_docs_start_hidden_and_selecting_a_row_does_not_open_them(cx: &mut TestAppContext) {
    let (_workspace, editor, cx) = open_with_schema(cx);
    assert!(!docs_drawn(cx), "Docs are hidden by default");
    select(&editor, cx, "country(code: ID!): Country", "down");
    press(cx, "down");
    assert!(!docs_drawn(cx), "selecting rows never opens the Docs");
    let open = editor.read_with(cx, |editor, cx| editor.explorer().read(cx).docs_open());
    assert!(!open);
}

#[gpui::test]
fn test_docs_button_toggles_the_docs_which_follow_the_selection(cx: &mut TestAppContext) {
    let (_workspace, editor, cx) = open_with_schema(cx);
    select(&editor, cx, "country(code: ID!): Country", "down");
    let explorer_width = cx
        .debug_bounds(crate::graphql_explorer::EXPLORER_SELECTOR)
        .map(|bounds| bounds.size.width);

    click(cx, EXPLORER_DOCS_SELECTOR.to_string());
    assert!(docs_drawn(cx), "the Docs button opens the Docs");
    assert_eq!(docs_title(&editor, cx).as_deref(), Some("country"));

    select(
        &editor,
        cx,
        "countries(filter: CountryFilterInput): [Country!]!",
        "up",
    );
    assert_eq!(
        docs_title(&editor, cx).as_deref(),
        Some("countries"),
        "open Docs follow the selected field"
    );

    click(cx, EXPLORER_DOCS_SELECTOR.to_string());
    assert!(!docs_drawn(cx), "the Docs button closes the Docs again");
    assert_eq!(
        cx.debug_bounds(crate::graphql_explorer::EXPLORER_SELECTOR)
            .map(|bounds| bounds.size.width),
        explorer_width,
        "the Explorer keeps its width"
    );
}

#[gpui::test]
fn test_mutation_starts_folded_and_query_open(cx: &mut TestAppContext) {
    let (_workspace, editor, cx) = open_with_schema(cx);
    let rows = labels(&editor, cx);
    assert!(rows.contains(&String::from("MUTATION 2")), "{rows:?}");
    assert!(
        !rows.iter().any(|row| row.starts_with("renameCountry")),
        "Mutation's fields are folded away: {rows:?}"
    );
    assert!(
        rows.contains(&String::from("country(code: ID!): Country")),
        "Query is open: {rows:?}"
    );
    let mutation = row_index(&editor, cx, "MUTATION 2");
    assert_eq!(
        section_label(&editor, cx, mutation),
        "Mutation, 2 fields, collapsed"
    );
    let subscription = row_index(&editor, cx, "SUBSCRIPTION 0");
    assert_eq!(
        section_label(&editor, cx, subscription),
        "Subscription, none, empty"
    );
}

#[gpui::test]
fn test_clicking_a_section_header_folds_and_unfolds_it(cx: &mut TestAppContext) {
    let (_workspace, editor, cx) = open_with_schema(cx);
    let mutation = row_index(&editor, cx, "MUTATION 2");
    click(cx, format!("graphql-explorer-row-{mutation}"));
    let rows = labels(&editor, cx);
    assert!(
        rows.contains(&String::from("renameCountry: Country")),
        "a click unfolds Mutation: {rows:?}"
    );
    assert_eq!(
        section_label(&editor, cx, mutation),
        "Mutation, 2 fields, expanded"
    );
    click(cx, format!("graphql-explorer-row-{mutation}"));
    assert!(
        !labels(&editor, cx).contains(&String::from("renameCountry: Country")),
        "a second click folds it"
    );

    let subscription = row_index(&editor, cx, "SUBSCRIPTION 0");
    let before = labels(&editor, cx);
    click(cx, format!("graphql-explorer-row-{subscription}"));
    assert_eq!(
        labels(&editor, cx),
        before,
        "an empty section does not unfold"
    );
}

#[gpui::test]
fn test_section_header_folds_and_unfolds_from_the_keyboard(cx: &mut TestAppContext) {
    let (_workspace, editor, cx) = open_with_schema(cx);
    select(&editor, cx, "QUERY 6", "up");
    press(cx, "left");
    assert!(
        !labels(&editor, cx).contains(&String::from("country(code: ID!): Country")),
        "Left folds Query"
    );
    press(cx, "right");
    assert!(
        labels(&editor, cx).contains(&String::from("country(code: ID!): Country")),
        "Right unfolds Query"
    );

    select(&editor, cx, "MUTATION 2", "down");
    press(cx, "enter");
    assert!(
        labels(&editor, cx).contains(&String::from("renameCountry: Country")),
        "Enter unfolds Mutation"
    );
    press(cx, "space");
    assert!(
        !labels(&editor, cx).contains(&String::from("renameCountry: Country")),
        "Space folds it again"
    );
    press(cx, "down");
    assert_eq!(
        selected_label(&editor, cx),
        Some(String::from("MUTATION 2")),
        "the empty Subscription section is skipped"
    );
}

fn search(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, text: &str) {
    let input = editor.read_with(cx, |editor, cx| {
        editor.explorer().read(cx).search_input().clone()
    });
    input.update(cx, |input, cx| input.set_text(text, cx));
}

#[gpui::test]
fn test_search_finds_a_field_inside_a_folded_section(cx: &mut TestAppContext) {
    let (_workspace, editor, cx) = open_with_schema(cx);
    search(&editor, cx, "rename");
    cx.run_until_parked();
    draw_window(cx);
    let rows = labels(&editor, cx);
    assert!(
        rows.contains(&String::from("renameCountry: Country")),
        "the match inside folded Mutation is shown: {rows:?}"
    );

    search(&editor, cx, "");
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        !labels(&editor, cx).contains(&String::from("renameCountry: Country")),
        "clearing the search folds Mutation back"
    );
}

#[gpui::test]
fn test_folds_and_docs_are_remembered_per_request(cx: &mut TestAppContext) {
    let (workspace, editor, cx) = open_with_schema(cx);
    let id = editor.read_with(cx, |editor, _| editor.draft().id);
    let mutation = row_index(&editor, cx, "MUTATION 2");
    click(cx, format!("graphql-explorer-row-{mutation}"));
    select(&editor, cx, "QUERY 6", "up");
    click(cx, EXPLORER_DOCS_SELECTOR.to_string());

    // A tab reopened on the same request (its schema not fetched again) and a tab on
    // another request.
    let reopened = open_tab(&workspace, id, cx);
    let (mutation_open, docs_open) = reopened.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        (explorer.section_open("MUTATION", 2), explorer.docs_open())
    });
    assert!(mutation_open, "Mutation stays unfolded for this request");
    assert!(docs_open, "the Docs stay open for this request");

    let other = open_tab(&workspace, ItemId::new(), cx);
    let (mutation_open, query_open, docs_open) = other.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        (
            explorer.section_open("MUTATION", 2),
            explorer.section_open("QUERY", 6),
            explorer.docs_open(),
        )
    });
    assert!(
        !mutation_open && query_open && !docs_open,
        "another request starts from the defaults"
    );
}
