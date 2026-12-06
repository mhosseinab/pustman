//! Arguments versus fields (Figma 126:3714): an expanded field lists its ARGUMENTS
//! (`$` rows with a value box, input objects nesting) and then what it RETURNS
//! (checkbox rows), a legend explains both, and the Docs say which one is shown.

use gpui::{Entity, Focusable, VisualTestContext};
use ui::test_support::draw_window;

use super::{ARGUMENT_VALUE_PREFIX, EXPLORER_LEGEND_SELECTOR, EXPLORER_SELECTOR, ExplorerRow};
use crate::graphql_builder_view::{ARGUMENT_GLYPH_PREFIX, BUILDER_CHECK_PREFIX};
use crate::graphql_docs::{DOCS_USE_VARIABLE, GraphQlDocs};
use crate::graphql_editor::GraphQlEditor;
use crate::graphql_redesign_test_support::{
    bounds_of, click, countries_request, open_with_schema, painted, press, settle,
};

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

fn selected_label(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Option<String> {
    editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        explorer
            .selected_index()
            .and_then(|index| explorer.rows().get(index))
            .map(ExplorerRow::label)
    })
}

fn expand(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, keys: &[&str]) {
    // Tall enough that every row these tests measure is drawn.
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1600.)));
    editor.update(cx, |editor, cx| {
        editor.explorer().clone().update(cx, |explorer, cx| {
            for key in keys {
                explorer.expanded.insert((*key).to_string());
            }
            explorer.rebuild(cx);
        })
    });
    settle(cx);
}

/// Focus the tree and move down to the row labelled `label`.
fn select(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, label: &str) {
    cx.update(|window, cx| {
        let focus = editor.read(cx).explorer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    for _ in 0..60 {
        if selected_label(editor, cx).as_deref() == Some(label) {
            return;
        }
        press(cx, "down");
    }
    panic!("no row {label:?} in {:?}", labels(editor, cx));
}

fn query(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |editor, cx| editor.query_input().read(cx).text())
}

fn variables(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> serde_json::Value {
    let text = editor.read_with(cx, |editor, cx| editor.variables_input().read(cx).text());
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("variables are JSON: {text:?}"))
}

fn set_value(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, key: &str, value: &str) {
    editor.update(cx, |editor, cx| {
        editor.explorer().clone().update(cx, |explorer, cx| {
            explorer.set_argument_text(key.into(), value.to_string(), cx)
        })
    });
    settle(cx);
}

fn docs(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Entity<GraphQlDocs> {
    editor.read_with(cx, |editor, cx| editor.explorer().read(cx).docs().clone())
}

fn open_docs(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    editor.update(cx, |editor, cx| {
        editor
            .explorer()
            .clone()
            .update(cx, |explorer, cx| explorer.set_docs_open(true, cx))
    });
    settle(cx);
}

#[gpui::test]
fn test_an_expanded_field_lists_its_arguments_before_what_it_returns(
    cx: &mut gpui::TestAppContext,
) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    expand(&editor, cx, &["Query/country"]);
    let rows = labels(&editor, cx);
    let position = |label: &str| {
        rows.iter()
            .position(|row| row == label)
            .unwrap_or_else(|| panic!("no row {label:?} in {rows:?}"))
    };
    let field = position("country(code: ID!): Country");
    assert_eq!(position("ARGUMENTS 1"), field + 1);
    assert_eq!(position("code: ID! (argument)"), field + 2);
    assert_eq!(position("RETURNS Country"), field + 3);
    assert!(position("capital: String") > field + 3);
}

#[gpui::test]
fn test_a_field_without_arguments_shows_only_its_returns_group(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    expand(&editor, cx, &["Query/country", "Query/country/continent"]);
    let rows = labels(&editor, cx);
    let groups: Vec<&String> = rows
        .iter()
        .filter(|row| row.starts_with("ARGUMENTS") || row.starts_with("RETURNS"))
        .collect();
    assert_eq!(
        groups,
        vec!["ARGUMENTS 1", "RETURNS Country", "RETURNS Continent"],
        "continent has no arguments, so it has no ARGUMENTS label"
    );
}

#[gpui::test]
fn test_the_legend_appears_only_while_argument_rows_are_listed(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    assert!(!painted(cx, EXPLORER_LEGEND_SELECTOR));
    expand(&editor, cx, &["Query/country"]);
    assert!(painted(cx, EXPLORER_LEGEND_SELECTOR));
}

#[gpui::test]
fn test_keyboard_navigation_skips_the_group_labels(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    select(&editor, cx, "country(code: ID!): Country");
    press(cx, "right");
    press(cx, "down");
    assert_eq!(
        selected_label(&editor, cx).as_deref(),
        Some("code: ID! (argument)"),
        "Down passes over ARGUMENTS"
    );
    press(cx, "down");
    let label = selected_label(&editor, cx).unwrap_or_default();
    assert!(
        !label.starts_with("RETURNS"),
        "Down passes over RETURNS: {label:?}"
    );
    press(cx, "up");
    assert_eq!(
        selected_label(&editor, cx).as_deref(),
        Some("code: ID! (argument)"),
        "Up passes over RETURNS"
    );
}

#[gpui::test]
fn test_argument_rows_draw_a_dollar_glyph_and_no_checkbox(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    expand(&editor, cx, &["Query/country"]);
    assert!(painted(
        cx,
        &format!("{ARGUMENT_GLYPH_PREFIX}Query/country(code)")
    ));
    assert!(!painted(
        cx,
        &format!("{BUILDER_CHECK_PREFIX}Query/country(code)")
    ));
    assert!(
        painted(cx, &format!("{BUILDER_CHECK_PREFIX}Query/country/capital")),
        "output rows keep their checkboxes"
    );
    assert!(
        painted(cx, EXPLORER_LEGEND_SELECTOR),
        "the legend is drawn once argument rows are"
    );
}

#[gpui::test]
fn test_input_object_arguments_nest_their_input_fields_recursively(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    expand(
        &editor,
        cx,
        &[
            "Query/countries",
            "Query/countries(filter)",
            "Query/countries(filter.code)",
        ],
    );
    let rows = labels(&editor, cx);
    for label in [
        "filter: CountryFilterInput (argument)",
        "code: StringQueryOperatorInput (argument)",
        "eq: String (argument)",
    ] {
        assert!(rows.contains(&String::from(label)), "{label:?} in {rows:?}");
    }
    assert!(painted(
        cx,
        &format!("{ARGUMENT_GLYPH_PREFIX}Query/countries(filter.code.eq)")
    ));
    assert!(
        !painted(
            cx,
            &format!("{ARGUMENT_VALUE_PREFIX}Query/countries(filter.code)")
        ),
        "an input object expands instead of taking a value"
    );
}

#[gpui::test]
fn test_an_input_field_value_is_written_into_its_arguments_variable(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    expand(
        &editor,
        cx,
        &[
            "Query/countries",
            "Query/countries(filter)",
            "Query/countries(filter.code)",
        ],
    );
    set_value(&editor, cx, "Query/countries(filter.code.eq)", "BR");
    let query = query(&editor, cx);
    assert!(
        query.contains("countries(filter: $filter)"),
        "the argument is passed as a variable: {query:?}"
    );
    assert_eq!(
        variables(&editor, cx),
        serde_json::json!({ "filter": { "code": { "eq": "BR" } } })
    );
}

#[gpui::test]
fn test_a_typed_variable_passes_the_argument_its_variable(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    expand(&editor, cx, &["Query/country"]);
    set_value(&editor, cx, "Query/country(code)", "$code");
    let query = query(&editor, cx);
    assert!(
        query.contains("country(code: $code)") && query.contains("$code: ID!"),
        "{query:?}"
    );
}

#[gpui::test]
fn test_the_value_box_keeps_its_width_and_stays_inside_the_panel(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    expand(&editor, cx, &["Query/country"]);
    let shallow = bounds_of(cx, format!("{ARGUMENT_VALUE_PREFIX}Query/country(code)"))
        .size
        .width;
    expand(
        &editor,
        cx,
        &[
            "Query/countries",
            "Query/countries(filter)",
            "Query/countries(filter.code)",
        ],
    );
    let panel = bounds_of(cx, EXPLORER_SELECTOR.to_string());
    let deep = bounds_of(
        cx,
        format!("{ARGUMENT_VALUE_PREFIX}Query/countries(filter.code.regex)"),
    );
    assert!(
        (f32::from(deep.size.width) - f32::from(shallow)).abs() < 0.5,
        "the box is a fixed width at any depth: {:?} vs {shallow:?}",
        deep.size.width
    );
    assert!(
        deep.right() <= panel.right(),
        "the box never passes the panel's right edge"
    );
}

#[gpui::test]
fn test_docs_for_an_argument_show_its_kind_value_and_how_it_is_sent(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    select(&editor, cx, "country(code: ID!): Country");
    press(cx, "right");
    press(cx, "down");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    let (kind, title, sent_as) =
        docs.read_with(cx, |docs, _| (docs.kind(), docs.title(), docs.sent_as()));
    assert_eq!(kind, Some("ARGUMENT"));
    assert_eq!(title.as_deref(), Some("code"));
    assert_eq!(
        sent_as.as_deref(),
        Some("country(code: $code) { … }"),
        "an empty value is sent as its variable"
    );
    set_value(&editor, cx, "Query/country(code)", "BR");
    let sent_as = docs.read_with(cx, |docs, _| docs.sent_as());
    assert_eq!(sent_as.as_deref(), Some("country(code: \"BR\") { … }"));

    click(cx, DOCS_USE_VARIABLE.to_string());
    let text = editor.read_with(cx, |editor, cx| {
        editor
            .explorer()
            .read(cx)
            .argument_text("Query/country(code)")
            .map(str::to_string)
    });
    assert_eq!(text.as_deref(), Some("$code"), "Use variable fills the box");
}

#[gpui::test]
fn test_docs_for_a_field_show_its_kind_and_response_path(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    select(&editor, cx, "country(code: ID!): Country");
    press(cx, "right");
    select(&editor, cx, "capital: String");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    let (kind, path) = docs.read_with(cx, |docs, _| (docs.kind(), docs.response_path()));
    assert_eq!(kind, Some("FIELD"));
    assert_eq!(path.as_deref(), Some("data.country.capital"));
}

#[gpui::test]
fn test_docs_list_a_fields_own_arguments_in_argument_style(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    select(&editor, cx, "country(code: ID!): Country");
    open_docs(&editor, cx);
    let docs = docs(&editor, cx);
    let argument = docs.read_with(cx, |docs, _| {
        docs.rows().iter().any(|row| {
            matches!(
                row,
                crate::graphql_docs::DocsRow::Member { name, argument: true, .. }
                    if name.as_ref() == "code"
            )
        })
    });
    assert!(argument, "country's code argument is an argument row");
}

#[gpui::test]
fn test_a_value_for_an_object_fields_argument_leaves_a_valid_selection_set(
    cx: &mut gpui::TestAppContext,
) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    expand(
        &editor,
        cx,
        &[
            "Query/countries",
            "Query/countries(filter)",
            "Query/countries(filter.code)",
        ],
    );
    set_value(&editor, cx, "Query/countries(filter.code.eq)", "BR");
    let query = query(&editor, cx);
    assert!(
        query.contains("countries(filter: $filter) {\n    awsRegion\n  }"),
        "a field returning objects gets its first leaf (Country has no id): {query:?}"
    );
    assert!(
        http_engine::graphql_builder::selected_paths(&query).is_ok(),
        "{query:?}"
    );
}
