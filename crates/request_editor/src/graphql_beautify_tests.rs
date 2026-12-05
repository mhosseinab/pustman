//! Beautify on the GraphQL Query tab's two editors.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test};

use super::{
    GraphQlEditor, QUERY_BEAUTIFY_ERROR_SELECTOR, QUERY_BEAUTIFY_SELECTOR,
    VARIABLES_BEAUTIFY_ERROR_SELECTOR, VARIABLES_BEAUTIFY_SELECTOR,
};
use crate::send::set_http_client;

fn open<'a>(
    query: &str,
    variables: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<GraphQlEditor>, &'a mut VisualTestContext) {
    let transport = FakeTransport::new(cx.executor());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
    });
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Users"),
        url: String::from("http://example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from(query),
        variables: String::from(variables),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| GraphQlEditor::new(request, window, cx));
    editor.update(cx, |editor, cx| editor.set_variables_open(true, cx));
    draw_window(cx);
    (editor, cx)
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_clicking_query_beautify_formats_the_query_and_the_draft(cx: &mut TestAppContext) {
    let (editor, cx) = open("query Me{me{id name}}", "", cx);
    click(QUERY_BEAUTIFY_SELECTOR, cx);
    cx.read(|cx| {
        let editor = editor.read(cx);
        let expected = "query Me {\n  me {\n    id\n    name\n  }\n}";
        assert_eq!(editor.query_input().read(cx).text(), expected);
        assert_eq!(editor.draft().query, expected);
    });
}

#[gpui::test]
fn test_query_beautify_is_one_undo_step(cx: &mut TestAppContext) {
    let (editor, cx) = open("{a}", "", cx);
    click(QUERY_BEAUTIFY_SELECTOR, cx);
    let handle = cx.read(|cx| editor.read(cx).query_input().read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.dispatch_action(text_input::input::Undo);
    cx.read(|cx| assert_eq!(editor.read(cx).query_input().read(cx).text(), "{a}"));
}

#[gpui::test]
fn test_unbalanced_query_is_left_unchanged_and_says_why(cx: &mut TestAppContext) {
    let (editor, cx) = open("query { a {", "", cx);
    click(QUERY_BEAUTIFY_SELECTOR, cx);
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.query_input().read(cx).text(), "query { a {");
        assert!(editor.query_beautify_error().is_some());
    });
    assert!(cx.debug_bounds(QUERY_BEAUTIFY_ERROR_SELECTOR).is_some());
}

#[gpui::test]
fn test_clicking_variables_beautify_pretty_prints_the_json(cx: &mut TestAppContext) {
    let (editor, cx) = open("", "{\"id\":\"1\"}", cx);
    click(VARIABLES_BEAUTIFY_SELECTOR, cx);
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(
            editor.variables_input().read(cx).text(),
            "{\n  \"id\": \"1\"\n}"
        );
        assert_eq!(editor.draft().variables, "{\n  \"id\": \"1\"\n}");
    });
}

#[gpui::test]
fn test_invalid_variables_are_left_unchanged_and_say_why(cx: &mut TestAppContext) {
    let (editor, cx) = open("", "{\"id\":", cx);
    click(VARIABLES_BEAUTIFY_SELECTOR, cx);
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.variables_input().read(cx).text(), "{\"id\":");
        assert!(editor.variables_beautify_error().is_some());
    });
    assert!(cx.debug_bounds(VARIABLES_BEAUTIFY_ERROR_SELECTOR).is_some());
}
