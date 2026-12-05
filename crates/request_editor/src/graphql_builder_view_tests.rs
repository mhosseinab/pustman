//! The Explorer's checkbox query builder.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use ui::ToggleState;
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{BUILDER_BANNER_SELECTOR, BUILDER_CHECK_PREFIX, PARSE_ERROR_BANNER};
use crate::graphql_editor::GraphQlEditor;
use crate::graphql_explorer::{ExplorerRow, ExplorerState};
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");

pub(crate) fn open_with_schema<'a>(
    cx: &'a mut TestAppContext,
    query: &str,
) -> (Entity<GraphQlEditor>, &'a mut VisualTestContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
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
        query: String::from(query),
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
    assert_eq!(
        editor.read_with(cx, |editor, cx| editor.explorer().read(cx).state().clone()),
        ExplorerState::Loaded
    );
    (editor, cx)
}

pub(crate) fn query(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |editor, cx| editor.query_input().read(cx).text())
}

pub(crate) fn variables(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |editor, cx| editor.variables_input().read(cx).text())
}

pub(crate) fn check(
    editor: &Entity<GraphQlEditor>,
    cx: &mut VisualTestContext,
    key: &str,
) -> ToggleState {
    editor
        .read_with(cx, |editor, cx| editor.explorer().read(cx).check_state(key))
        .unwrap_or_else(|| panic!("row {key} has a checkbox"))
}

pub(crate) fn press(cx: &mut VisualTestContext, key: &str) {
    press_key(cx, key);
    cx.run_until_parked();
    draw_window(cx);
}

pub(crate) fn focus_tree(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let focus = editor.read(cx).explorer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
}

/// Move the selection down to the row whose label starts with `prefix`.
pub(crate) fn select(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, prefix: &str) {
    for _ in 0..40 {
        let label = editor.read_with(cx, |editor, cx| {
            let explorer = editor.explorer().read(cx);
            let index = explorer.selected_index()?;
            explorer.rows().get(index).map(ExplorerRow::label)
        });
        if label.is_some_and(|label| label.starts_with(prefix)) {
            return;
        }
        press(cx, "down");
    }
    panic!("no row starting {prefix:?}");
}

/// Edit the query as a user would, then let the debounced re-parse run.
pub(crate) fn type_query(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, text: &str) {
    editor.update_in(cx, |editor, window, cx| {
        editor
            .query_input()
            .update(cx, |area, cx| area.replace_all(text, window, cx))
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn ticking_field_updates_query(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    let selector = format!("{BUILDER_CHECK_PREFIX}Query/continents");
    let bounds = cx
        .debug_bounds(Box::leak(selector.into_boxed_str()))
        .expect("the continents row draws its checkbox");
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        query(&editor, cx).contains("continents"),
        "clicking the checkbox adds the field: {:?}",
        query(&editor, cx)
    );
    assert_eq!(
        check(&editor, cx, "Query/continents"),
        ToggleState::Indeterminate
    );
    editor.update_in(cx, |editor, window, cx| {
        let focus = editor.query_input().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    press(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        },
    );
    assert_eq!(query(&editor, cx), "", "one undo reverts the whole tick");
}

#[gpui::test]
fn editing_query_reticks_tree(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    assert_eq!(check(&editor, cx, "Query/country"), ToggleState::Unselected);
    type_query(
        &editor,
        cx,
        "query {\n  country(code: \"BR\") {\n    name\n  }\n}",
    );
    assert_eq!(
        check(&editor, cx, "Query/country"),
        ToggleState::Indeterminate,
        "a parent with some of its fields selected is partial"
    );
    assert_eq!(
        check(&editor, cx, "Query/country/name"),
        ToggleState::Selected
    );
    assert_eq!(
        check(&editor, cx, "Query/country/capital"),
        ToggleState::Unselected
    );
    assert_eq!(
        check(&editor, cx, "Query/country(code)"),
        ToggleState::Selected
    );
}

#[gpui::test]
fn argument_value_adds_variable_json(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    focus_tree(&editor, cx);
    select(&editor, cx, "country(");
    press(cx, "right");
    select(&editor, cx, "code: ID! (argument)");
    let input = editor.read_with(cx, |editor, cx| {
        editor.explorer().read(cx).argument_value_input().clone()
    });
    cx.update(|window, cx| {
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    cx.simulate_input("BR");
    cx.run_until_parked();
    press(cx, "enter");
    let query = query(&editor, cx);
    assert!(
        query.contains("country(code: $code)") && query.contains("$code: ID!"),
        "the argument becomes a declared variable: {query:?}"
    );
    let variables: serde_json::Value =
        serde_json::from_str(&variables(&editor, cx)).expect("variables are JSON");
    assert_eq!(variables, serde_json::json!({ "code": "BR" }));
    assert_eq!(
        check(&editor, cx, "Query/country(code)"),
        ToggleState::Selected
    );
}

#[gpui::test]
fn parse_error_disables_checkboxes_with_banner(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    assert!(cx.debug_bounds(BUILDER_BANNER_SELECTOR).is_none());
    let broken = "query {\n  country(code: ";
    type_query(&editor, cx, broken);
    assert!(
        cx.debug_bounds(BUILDER_BANNER_SELECTOR).is_some(),
        "the banner says why the checkboxes are off: {PARSE_ERROR_BANNER}"
    );
    focus_tree(&editor, cx);
    select(&editor, cx, "continents");
    press(cx, "space");
    assert_eq!(
        query(&editor, cx),
        broken,
        "a broken query is never rewritten"
    );
    type_query(&editor, cx, "{ continents { code } }");
    assert!(cx.debug_bounds(BUILDER_BANNER_SELECTOR).is_none());
}

#[gpui::test]
fn space_toggles_focused_row(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    focus_tree(&editor, cx);
    select(&editor, cx, "languages");
    press(cx, "space");
    assert!(
        query(&editor, cx).contains("languages"),
        "{:?}",
        query(&editor, cx)
    );
    assert_eq!(
        check(&editor, cx, "Query/languages"),
        ToggleState::Indeterminate
    );
    press(cx, "space");
    assert!(
        !query(&editor, cx).contains("languages"),
        "{:?}",
        query(&editor, cx)
    );
    assert_eq!(
        check(&editor, cx, "Query/languages"),
        ToggleState::Unselected
    );
}
