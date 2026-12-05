//! The builder's argument values and parse-error state (review fixes): commit on
//! Enter, one undo step, the query's own `$variable`, type coercion, kept ticks.

use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use ui::ToggleState;
use ui::test_support::draw_window;

use crate::graphql_builder_view::tests::{
    check, focus_tree, open_with_schema, press, query, select, type_query, variables,
};
use crate::graphql_editor::GraphQlEditor;

fn undo(cx: &mut VisualTestContext) {
    press(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        },
    );
}

fn focus_country_code_value(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    focus_tree(editor, cx);
    select(editor, cx, "country(");
    press(cx, "right");
    select(editor, cx, "code: ID! (argument)");
    let input = editor.read_with(cx, |editor, cx| {
        editor.explorer().read(cx).argument_value_input().clone()
    });
    cx.update(|window, cx| {
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
}

/// Select `country(code)`'s row, type `value` in its box and press Enter.
fn commit_country_code(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, value: &str) {
    focus_country_code_value(editor, cx);
    cx.simulate_input(value);
    cx.run_until_parked();
    press(cx, "enter");
}

#[gpui::test]
fn unparseable_query_keeps_last_ticks_disabled(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    type_query(&editor, cx, "{ continents { code } }");
    assert_eq!(
        check(&editor, cx, "Query/continents/code"),
        ToggleState::Selected
    );
    type_query(&editor, cx, "{ continents { code } ");
    let disabled = editor.read_with(cx, |editor, cx| {
        editor.explorer().read(cx).checks_disabled()
    });
    assert!(disabled, "a broken query disables the checkboxes");
    assert_eq!(
        check(&editor, cx, "Query/continents/code"),
        ToggleState::Selected,
        "the last good selection stays ticked while the query is broken"
    );
}

#[gpui::test]
fn argument_value_commits_on_enter_as_one_undo_step(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    editor.update(cx, |editor, cx| editor.set_variables_open(true, cx));
    focus_country_code_value(&editor, cx);
    cx.simulate_input("BR");
    cx.run_until_parked();
    assert_eq!(query(&editor, cx), "", "typing alone does not commit");
    press(cx, "enter");
    assert!(
        query(&editor, cx).contains("$code"),
        "{:?}",
        query(&editor, cx)
    );
    let value: serde_json::Value =
        serde_json::from_str(&variables(&editor, cx)).expect("variables are JSON");
    assert_eq!(value, serde_json::json!({ "code": "BR" }));

    editor.update_in(cx, |editor, window, cx| {
        let focus = editor.variables_input().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    undo(cx);
    assert_eq!(
        variables(&editor, cx),
        "",
        "one undo reverts the tick and value"
    );
    editor.update_in(cx, |editor, window, cx| {
        let focus = editor.query_input().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    undo(cx);
    assert_eq!(query(&editor, cx), "", "one undo reverts the tick");
}

#[gpui::test]
fn argument_value_goes_to_the_variable_the_query_names(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    type_query(&editor, cx, "query($c: ID!){country(code:$c){name}}");
    editor.update_in(cx, |editor, window, cx| {
        editor
            .variables_input()
            .update(cx, |area, cx| area.replace_all("{\"c\": null}", window, cx))
    });
    cx.run_until_parked();
    commit_country_code(&editor, cx, "BR");
    let value: serde_json::Value =
        serde_json::from_str(&variables(&editor, cx)).expect("variables are JSON");
    assert_eq!(value, serde_json::json!({ "c": "BR" }));
}

#[gpui::test]
fn argument_value_is_coerced_by_schema_type(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, "");
    commit_country_code(&editor, cx, "12");
    let value: serde_json::Value =
        serde_json::from_str(&variables(&editor, cx)).expect("variables are JSON");
    assert_eq!(
        value,
        serde_json::json!({ "code": "12" }),
        "12 into ID is a string"
    );
}

#[test]
fn argument_json_follows_the_argument_type() {
    use crate::graphql_builder_view::argument_json;
    assert_eq!(argument_json("12", true), "\"12\"", "12 into ID");
    assert_eq!(argument_json("true", false), "true", "true into Boolean");
    assert_eq!(
        argument_json("{{limit}}", false),
        "{{limit}}",
        "{{limit}} into Int"
    );
    assert_eq!(
        argument_json("{{token}}", true),
        "\"{{token}}\"",
        "{{token}} into String"
    );
    assert_eq!(argument_json("\"{{token}}\"", true), "\"{{token}}\"");
    assert_eq!(argument_json("BR", true), "\"BR\"");
    assert_eq!(argument_json("", false), "null");
}
