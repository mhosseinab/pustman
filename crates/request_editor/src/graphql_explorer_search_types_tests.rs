//! The Explorer's search matching more than field names — a field found only by its
//! return type, argument rows found by name and by type — and Enter on rows whose
//! arguments are optional: an argument row inserts `name: $name`, a field whose
//! arguments are all optional inserts its bare name.

use gpui::{Entity, Focusable, VisualTestContext};
use ui::test_support::draw_window;

use super::ExplorerRow;
use crate::graphql_editor::GraphQlEditor;
use crate::graphql_redesign_test_support::{countries_request, open_with_schema, press, settle};

fn rows(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Vec<ExplorerRow> {
    editor.read_with(cx, |editor, cx| editor.explorer().read(cx).rows().to_vec())
}

fn field_keys(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Vec<String> {
    rows(editor, cx)
        .iter()
        .filter_map(|row| match row {
            ExplorerRow::Field { key, .. } => Some(key.to_string()),
            _ => None,
        })
        .collect()
}

fn argument_keys(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Vec<String> {
    rows(editor, cx)
        .iter()
        .filter_map(|row| match row {
            ExplorerRow::Argument { key, .. } => Some(key.to_string()),
            _ => None,
        })
        .collect()
}

fn search(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, text: &str) {
    editor.update(cx, |editor, cx| {
        let input = editor.explorer().read(cx).search_input().clone();
        input.update(cx, |input, cx| input.set_text(text, cx));
    });
    settle(cx);
}

fn expand(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, key: &str) {
    editor.update(cx, |editor, cx| {
        editor.explorer().clone().update(cx, |explorer, cx| {
            explorer.expanded.insert(key.to_string());
            explorer.rebuild(cx);
        })
    });
    settle(cx);
}

fn selected_key(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Option<String> {
    editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        explorer
            .selected_index()
            .and_then(|index| explorer.rows().get(index))
            .map(|row| row.key().to_string())
    })
}

/// Focus the tree and arrow down to the row whose key is `key`.
fn select(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, key: &str) {
    cx.update(|window, cx| {
        let focus = editor.read(cx).explorer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    for _ in 0..60 {
        if selected_key(editor, cx).as_deref() == Some(key) {
            return;
        }
        press(cx, "down");
    }
    panic!("no row {key:?} in {:?}", rows(editor, cx));
}

fn query(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |editor, cx| editor.query_input().read(cx).text())
}

#[gpui::test]
fn test_search_finds_a_field_by_its_return_type_alone(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    // `continents: [Continent!]!` — "continent!" is in its type, not its name.
    search(&editor, cx, "Continent!");
    let keys = field_keys(&editor, cx);
    assert!(
        keys.iter().any(|key| key == "Query/continents"),
        "the field whose return type matches is listed: {keys:?}"
    );
    assert!(
        !keys.iter().any(|key| key == "Query/continent"),
        "`continent: Continent` matches neither by name nor type: {keys:?}"
    );
}

#[gpui::test]
fn test_search_finds_a_nested_field_by_its_return_type_alone(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    // `Language.rtl: Boolean!` is the only Boolean near the roots.
    search(&editor, cx, "boolean");
    let keys = field_keys(&editor, cx);
    assert!(
        keys.iter().any(|key| key == "Query/language/rtl"),
        "a nested field found by its type alone: {keys:?}"
    );
}

#[gpui::test]
fn test_search_lists_argument_rows_matching_by_name(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    search(&editor, cx, "filter");
    let arguments = argument_keys(&editor, cx);
    for expected in [
        "Query/continents(filter)",
        "Query/countries(filter)",
        "Query/languages(filter)",
    ] {
        assert!(
            arguments.iter().any(|key| key == expected),
            "{expected} is listed under the search: {arguments:?}"
        );
    }
    assert!(
        field_keys(&editor, cx)
            .iter()
            .any(|key| key == "Query/countries"),
        "the field holding a matching argument is drawn as its parent"
    );
    assert!(
        !arguments.iter().any(|key| key == "Query/country(code)"),
        "an argument that does not match stays out: {arguments:?}"
    );
}

#[gpui::test]
fn test_search_lists_argument_rows_matching_by_type(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    search(&editor, cx, "CountryFilterInput");
    let arguments = argument_keys(&editor, cx);
    assert!(
        arguments.iter().any(|key| key == "Query/countries(filter)"),
        "the argument typed CountryFilterInput is listed: {arguments:?}"
    );
    assert!(
        !arguments
            .iter()
            .any(|key| key == "Query/continents(filter)"),
        "a filter of another input type stays out: {arguments:?}"
    );
}

#[gpui::test]
fn test_enter_on_an_optional_argument_row_inserts_it_with_its_variable(
    cx: &mut gpui::TestAppContext,
) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    expand(&editor, cx, "Query/countries");
    select(&editor, cx, "Query/countries(filter)");
    assert!(
        rows(&editor, cx).iter().any(|row| matches!(
            row,
            ExplorerRow::Argument { key, required: false, .. } if key.as_ref() == "Query/countries(filter)"
        )),
        "the filter argument is optional"
    );

    press(cx, "enter");

    assert_eq!(query(&editor, cx), "filter: $filter");
}

#[gpui::test]
fn test_enter_on_a_field_with_only_optional_arguments_inserts_its_bare_name(
    cx: &mut gpui::TestAppContext,
) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    select(&editor, cx, "Query/countries");

    press(cx, "enter");

    assert_eq!(
        query(&editor, cx),
        "countries",
        "no required argument, so no parentheses"
    );
}
