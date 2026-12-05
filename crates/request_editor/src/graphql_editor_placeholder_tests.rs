//! Board 25:491 draws only a title above each Query-tab editor; the "what to write"
//! guidance lives on as each editor's placeholder instead of a hint line.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, TestAppContext};
use http_engine::{FakeTransport, HttpClient};
use text_input::input::PLACEHOLDER_SELECTOR;
use ui::test_support::{draw_window, init_test};

use super::{GraphQlEditor, QUERY_HINT, VARIABLES_HINT};
use crate::send::set_http_client;

#[gpui::test]
fn test_query_tab_hints_are_editor_placeholders_not_lines(cx: &mut TestAppContext) {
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
        query: String::new(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| GraphQlEditor::new(request, window, cx));
    draw_window(cx);

    assert!(
        cx.debug_bounds("graphql-query-hint").is_none()
            && cx.debug_bounds("graphql-variables-hint").is_none(),
        "no hint line sits under the editor titles"
    );
    assert!(
        cx.debug_bounds(PLACEHOLDER_SELECTOR).is_some(),
        "an empty editor paints its placeholder"
    );
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.query_input().read(cx).placeholder(), QUERY_HINT);
        assert_eq!(
            editor.variables_input().read(cx).placeholder(),
            VARIABLES_HINT
        );
    });
}
