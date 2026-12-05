//! The Docs column beside the schema Explorer.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{
    DOCS_CRUMB_PREFIX, DOCS_DEPRECATED_PREFIX, DOCS_DEPRECATION, DOCS_ROW_PREFIX, DOCS_SELECTOR,
    DOCS_SIGNATURE, DOCS_TYPE_LINK_PREFIX, DocsRow, GraphQlDocs,
};
use crate::graphql_editor::GraphQlEditor;
use crate::graphql_explorer::ExplorerRow;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");

/// The countries schema with `Country.native` deprecated.
fn countries_with_deprecated_native() -> String {
    let mut document: serde_json::Value =
        serde_json::from_slice(COUNTRIES.as_bytes()).expect("fixture parses");
    let types = document["data"]["__schema"]["types"]
        .as_array_mut()
        .expect("types");
    let country = types
        .iter_mut()
        .find(|ty| ty["name"] == "Country")
        .expect("Country type");
    let native = country["fields"]
        .as_array_mut()
        .expect("fields")
        .iter_mut()
        .find(|field| field["name"] == "native")
        .expect("native field");
    native["isDeprecated"] = serde_json::Value::Bool(true);
    native["deprecationReason"] = serde_json::Value::from("Use `name`.");
    document.to_string()
}

fn open_with_schema(
    cx: &mut TestAppContext,
    schema: String,
) -> (Entity<GraphQlEditor>, &mut VisualTestContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, schema);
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
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

fn docs(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Entity<GraphQlDocs> {
    editor.read_with(cx, |editor, cx| editor.explorer().read(cx).docs().clone())
}

fn press(cx: &mut VisualTestContext, key: &str) {
    press_key(cx, key);
    cx.run_until_parked();
    draw_window(cx);
}

/// Select the Explorer row labelled `label` with the keyboard.
fn select(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, label: &str) {
    cx.update(|window, cx| {
        let focus = editor.read(cx).explorer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    for _ in 0..40 {
        let selected = editor.read_with(cx, |editor, cx| {
            let explorer = editor.explorer().read(cx);
            explorer
                .selected_index()
                .and_then(|index| explorer.rows().get(index))
                .map(ExplorerRow::label)
        });
        if selected.as_deref() == Some(label) {
            return;
        }
        press(cx, "down");
    }
    panic!("no Explorer row {label:?}");
}

/// Open the Docs column, which starts hidden.
fn open_docs(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    editor.update(cx, |editor, cx| {
        editor
            .explorer()
            .update(cx, |explorer, cx| explorer.set_docs_open(true, cx))
    });
    draw_window(cx);
}

fn row_labels(docs: &Entity<GraphQlDocs>, cx: &mut VisualTestContext) -> Vec<String> {
    docs.read_with(cx, |docs, _| {
        docs.rows().iter().map(DocsRow::label).collect()
    })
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

#[gpui::test]
fn docs_show_signature_and_args(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, COUNTRIES.to_string());
    select(&editor, cx, "country(code: ID!): Country");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    assert!(
        cx.debug_bounds(DOCS_SELECTOR).is_some(),
        "the Docs column is drawn for a selected field"
    );
    let (title, signature, crumbs) = docs.read_with(cx, |docs, _| {
        (docs.title(), docs.signature(), docs.crumbs())
    });
    assert_eq!(title.as_deref(), Some("country"));
    assert_eq!(
        signature.as_deref(),
        Some("Query.country(code: ID!): Country")
    );
    assert_eq!(crumbs, vec![String::from("Query")]);
    let rows = row_labels(&docs, cx);
    assert!(rows.contains(&String::from("TYPE Country")), "{rows:?}");
    assert!(
        rows.contains(&String::from("name: String!")),
        "the return type's fields are listed with their types: {rows:?}"
    );
    assert!(
        rows.contains(&String::from("ARGUMENTS (country)")),
        "{rows:?}"
    );
    assert!(
        rows.contains(&String::from("code: ID! required")),
        "a required argument says so: {rows:?}"
    );
}

#[gpui::test]
fn type_link_navigates_and_breadcrumb_goes_back(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, COUNTRIES.to_string());
    select(&editor, cx, "country(code: ID!): Country");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    let index = row_labels(&docs, cx)
        .iter()
        .position(|row| row == "continent: Continent!")
        .expect("Country lists its continent");
    click(cx, format!("{DOCS_TYPE_LINK_PREFIX}Continent-{index}"));
    let (title, signature, crumbs) = docs.read_with(cx, |docs, _| {
        (docs.title(), docs.signature(), docs.crumbs())
    });
    assert_eq!(
        title.as_deref(),
        Some("Continent"),
        "the type link opened it"
    );
    assert_eq!(signature.as_deref(), Some("type Continent"));
    assert_eq!(crumbs, vec![String::from("Query"), String::from("country")]);
    assert!(row_labels(&docs, cx).contains(&String::from("FIELDS")));

    click(cx, format!("{DOCS_CRUMB_PREFIX}1"));
    let (title, crumbs) = docs.read_with(cx, |docs, _| (docs.title(), docs.crumbs()));
    assert_eq!(title.as_deref(), Some("country"), "the crumb went back");
    assert_eq!(crumbs, vec![String::from("Query")]);
}

#[gpui::test]
fn deprecated_field_shows_reason(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_with_deprecated_native());
    select(&editor, cx, "country(code: ID!): Country");
    let docs = docs(&editor, cx);
    let rows = row_labels(&docs, cx);
    assert!(
        rows.contains(&String::from("native: String! (deprecated: Use `name`.)")),
        "the member row carries the reason: {rows:?}"
    );
    docs.update(cx, |docs, cx| docs.open_field("Country", "native", cx));
    draw_window(cx);
    let deprecation = docs.read_with(cx, |docs, _| docs.deprecation());
    assert_eq!(deprecation.as_deref(), Some("Use `name`."));
}

fn drawn(cx: &mut VisualTestContext, selector: String) -> bool {
    let selector: &'static str = selector.leak();
    cx.debug_bounds(selector).is_some()
}

fn row_index(docs: &Entity<GraphQlDocs>, cx: &mut VisualTestContext, label: &str) -> usize {
    row_labels(docs, cx)
        .iter()
        .position(|row| row == label)
        .unwrap_or_else(|| panic!("no Docs row {label:?}"))
}

fn docs_title(docs: &Entity<GraphQlDocs>, cx: &mut VisualTestContext) -> Option<String> {
    docs.read_with(cx, |docs, _| docs.title())
}

fn docs_focused(docs: &Entity<GraphQlDocs>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| docs.read(cx).focus_handle(cx).is_focused(window))
}

#[gpui::test]
fn test_selected_field_draws_its_signature_and_member_rows(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, COUNTRIES.to_string());
    select(&editor, cx, "country(code: ID!): Country");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    assert!(
        drawn(cx, DOCS_SIGNATURE.to_string()),
        "the signature is on screen"
    );
    let heading = row_index(&docs, cx, "TYPE Country");
    let member = row_index(&docs, cx, "name: String!");
    assert!(drawn(cx, format!("{DOCS_ROW_PREFIX}{heading}")));
    docs.update(cx, |docs, cx| docs.reveal_row(member, cx));
    draw_window(cx);
    assert!(drawn(cx, format!("{DOCS_ROW_PREFIX}{member}")));
}

#[gpui::test]
fn test_deprecated_field_draws_banner_and_deprecated_row(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_with_deprecated_native());
    select(&editor, cx, "country(code: ID!): Country");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    let index = row_index(&docs, cx, "native: String! (deprecated: Use `name`.)");
    docs.update(cx, |docs, cx| docs.reveal_row(index, cx));
    draw_window(cx);
    assert!(
        drawn(cx, format!("{DOCS_DEPRECATED_PREFIX}{index}")),
        "the deprecated row shows its note"
    );
    assert!(!drawn(cx, DOCS_DEPRECATION.to_string()));
    press(cx, "right");
    select(&editor, cx, "native: String!");
    assert_eq!(docs_title(&docs, cx).as_deref(), Some("native"));
    assert!(
        drawn(cx, DOCS_DEPRECATION.to_string()),
        "the banner is on screen"
    );
}

#[gpui::test]
fn test_reselecting_the_same_explorer_row_returns_docs_to_it(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, COUNTRIES.to_string());
    select(&editor, cx, "country(code: ID!): Country");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    let index = row_index(&docs, cx, "continent: Continent!");
    click(cx, format!("{DOCS_TYPE_LINK_PREFIX}Continent-{index}"));
    assert_eq!(docs_title(&docs, cx).as_deref(), Some("Continent"));
    let row = editor.read_with(cx, |editor, cx| {
        editor
            .explorer()
            .read(cx)
            .selected_index()
            .expect("a selection")
    });
    click(cx, format!("graphql-explorer-row-{row}"));
    assert_eq!(
        docs_title(&docs, cx).as_deref(),
        Some("country"),
        "selecting the row again resets Docs"
    );
}

#[gpui::test]
fn test_keyboard_follows_a_link_and_a_crumb(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, COUNTRIES.to_string());
    select(&editor, cx, "country(code: ID!): Country");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    let index = row_index(&docs, cx, "continent: Continent!");
    click(cx, format!("{DOCS_TYPE_LINK_PREFIX}Continent-{index}"));
    assert_eq!(docs_title(&docs, cx).as_deref(), Some("Continent"));
    assert!(docs_focused(&docs, cx), "focus stays in Docs after a link");

    press(cx, "tab");
    press(cx, "tab");
    press(cx, "enter");
    assert_ne!(
        docs_title(&docs, cx).as_deref(),
        Some("Continent"),
        "Enter followed the link"
    );
    assert!(docs_focused(&docs, cx), "focus returns to the Docs title");

    // The crumb just before the title is the previous page.
    press(cx, "shift-tab");
    press(cx, "enter");
    assert_eq!(
        docs_title(&docs, cx).as_deref(),
        Some("Continent"),
        "Enter took the crumb"
    );
    assert!(docs_focused(&docs, cx), "focus stays in Docs after a crumb");
}
