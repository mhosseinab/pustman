//! The Query tab's two stacked editors line up on the left edge whatever they hold: only
//! the query editor used to carry a hint line, which shifted its box; since then
//! the query editor sits above the variables editor.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, TestAppContext};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test};

use super::GraphQlEditor;
use crate::send::set_http_client;

fn graphql_request(query: &str) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Users"),
        url: String::from("http://example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: query.to_string(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

/// The painted (left, top) of the query and the variables editor.
fn editor_origins(cx: &mut TestAppContext, query: &str) -> ((f32, f32), (f32, f32)) {
    let transport = FakeTransport::new(cx.executor());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
    });
    let request = graphql_request(query);
    let (editor, cx) = cx.add_window_view(|window, cx| GraphQlEditor::new(request, window, cx));
    editor.update(cx, |editor, cx| editor.set_variables_open(true, cx));
    draw_window(cx);
    cx.read(|cx| {
        let editor = editor.read(cx);
        let query = editor
            .query_input()
            .read(cx)
            .painted_bounds()
            .expect("the query editor is painted");
        let variables = editor
            .variables_input()
            .read(cx)
            .painted_bounds()
            .expect("the variables editor is painted");
        (
            (f32::from(query.left()), f32::from(query.top())),
            (f32::from(variables.left()), f32::from(variables.top())),
        )
    })
}

#[gpui::test]
fn test_empty_query_and_variables_editors_start_at_one_height(cx: &mut TestAppContext) {
    let ((query_left, query_top), (variables_left, variables_top)) = editor_origins(cx, "");
    assert!(
        (query_left - variables_left).abs() < 0.5,
        "the empty query editor's box lines up with the variables box on the left: {query_left} vs {variables_left}"
    );
    assert!(
        query_top < variables_top,
        "the empty query editor's box sits above the variables box: {query_top} vs {variables_top}"
    );
}

#[gpui::test]
fn test_written_query_and_variables_editors_start_at_one_height(cx: &mut TestAppContext) {
    let ((query_left, query_top), (variables_left, variables_top)) =
        editor_origins(cx, "{ me { id } }");
    assert!(
        (query_left - variables_left).abs() < 0.5,
        "a written query's box lines up with the variables box on the left: {query_left} vs {variables_left}"
    );
    assert!(
        query_top < variables_top,
        "a written query's box sits above the variables box: {query_top} vs {variables_top}"
    );
}
