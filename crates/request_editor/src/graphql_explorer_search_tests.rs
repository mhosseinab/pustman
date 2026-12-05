//! The Explorer's search reaching nested fields, its one selected row, and the single
//! "Fetching schema…" while the schema loads.

use std::time::Duration;

use gpui::{Focusable, Modifiers, TestAppContext};
use http_engine::FakeTransport;

use super::{EXPLORER_CANCEL_SELECTOR, ExplorerRow, ExplorerState, FETCHING_LINE_SELECTOR};
use crate::graphql_redesign_test_support::{
    COUNTRIES, bounds_of, countries_request, open_request, open_with_schema, painted, press, settle,
};

fn field_keys(
    editor: &gpui::Entity<crate::graphql_editor::GraphQlEditor>,
    cx: &mut gpui::VisualTestContext,
) -> Vec<String> {
    editor.read_with(cx, |editor, cx| {
        editor
            .explorer()
            .read(cx)
            .rows()
            .iter()
            .filter_map(|row| match row {
                ExplorerRow::Field { key, .. } => Some(key.to_string()),
                _ => None,
            })
            .collect()
    })
}

fn search(
    editor: &gpui::Entity<crate::graphql_editor::GraphQlEditor>,
    cx: &mut gpui::VisualTestContext,
    text: &str,
) {
    editor.update(cx, |editor, cx| {
        let input = editor.explorer().read(cx).search_input().clone();
        input.update(cx, |input, cx| input.set_text(text, cx));
    });
    settle(cx);
}

#[gpui::test]
fn test_searching_code_finds_the_nested_code_fields_of_folded_types(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("{ continents { code } }", ""));
    search(&editor, cx, "code");
    let keys = field_keys(&editor, cx);
    for expected in [
        "Query/continent/code",
        "Query/country/code",
        "Query/language/code",
    ] {
        assert!(
            keys.iter().any(|key| key == expected),
            "{expected} is listed under the search: {keys:?}"
        );
    }
    let (query_count, expanded) = editor.read_with(cx, |editor, cx| {
        let rows = editor.explorer().read(cx).rows();
        let count = rows.iter().find_map(|row| match row {
            ExplorerRow::Section { label, count } if label.as_ref() == "QUERY" => Some(*count),
            _ => None,
        });
        let expanded = rows.iter().any(|row| {
            matches!(row, ExplorerRow::Field { key, expanded: true, .. } if key.as_ref() == "Query/continent")
        });
        (count, expanded)
    });
    assert!(
        query_count.is_some_and(|count| count > 0),
        "the Query section counts the root fields with a match ({query_count:?})"
    );
    assert!(expanded, "a parent of a match is drawn open");

    search(&editor, cx, "");
    assert!(
        !field_keys(&editor, cx)
            .iter()
            .any(|key| key == "Query/continent/code"),
        "clearing the search folds the fields back"
    );
}

#[gpui::test]
fn test_the_shallowest_matches_win_and_a_miss_ends_with_none(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("{ continents { code } }", ""));
    search(&editor, cx, "name");
    let keys = field_keys(&editor, cx);
    assert!(
        keys.iter().any(|key| key == "Query/country/name"),
        "{keys:?}"
    );
    assert!(
        !keys.iter().any(|key| key == "Query/country/continent/name"),
        "a deeper match waits while a nearer one shows: {keys:?}"
    );

    // Countries' types are cyclic (Country.continent.countries…); a miss still ends.
    search(&editor, cx, "no-such-field");
    assert!(field_keys(&editor, cx).is_empty());
}

#[gpui::test]
fn test_only_the_selected_explorer_row_stays_filled_after_a_key_move(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("{ continents { code } }", ""));
    let second = bounds_of(cx, String::from("graphql-explorer-row-2"));
    cx.simulate_mouse_move(second.center(), None, Modifiers::none());
    settle(cx);
    let hovered = editor.read_with(cx, |editor, cx| {
        editor.explorer().read(cx).hovered_row().cloned()
    });
    assert!(hovered.is_some(), "the row under the pointer is hovered");

    let focus = editor.read_with(cx, |editor, cx| editor.explorer().read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    press(cx, "down");
    let (hovered, selected) = editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        (explorer.hovered_row().cloned(), explorer.selected_index())
    });
    assert!(selected.is_some(), "a row is selected");
    assert_eq!(
        hovered, None,
        "moving the selection with the keys clears the hover, so one row is filled"
    );
}

#[gpui::test]
fn test_fetching_schema_is_said_once_while_loading(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_secs(30), 200, COUNTRIES);
    let (editor, cx) = open_request(cx, &transport, countries_request("", ""));
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    settle(cx);
    let (state, line) = editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        (
            explorer.state().clone(),
            explorer.schema_line().map(|line| line.text.to_string()),
        )
    });
    assert_eq!(state, ExplorerState::Fetching);
    assert_eq!(line.as_deref(), Some("Fetching schema…"));
    assert!(
        !painted(cx, FETCHING_LINE_SELECTOR),
        "the body does not repeat the schema line"
    );
    assert!(
        painted(cx, EXPLORER_CANCEL_SELECTOR),
        "Cancel stays reachable"
    );
}
