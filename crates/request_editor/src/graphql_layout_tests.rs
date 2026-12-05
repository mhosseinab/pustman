//! The GraphQL Query tab's layout (Figma 103:1528): Query above a shorter
//! Variables editor with one row handle between them, and a request/response split
//! default of its own that gives the request pane more height than a REST tab.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{
    AppContext, Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext,
    point, px, size,
};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test};
use workspace::PaneSplits;
use workspace::pane_splits::{GRAPHQL_REQUEST_RESPONSE_DEFAULT, GraphQlSplit};

use super::{COLUMNS_HANDLE_SELECTOR, GraphQlEditor};
use crate::response_split::SPLIT_HANDLE_SELECTOR;
use crate::send::set_http_client;

fn graphql_request() -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: String::from("http://example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("query Countries { countries { code } }"),
        variables: String::from("{}"),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn open_editor(cx: &mut TestAppContext) -> (Entity<GraphQlEditor>, &mut VisualTestContext) {
    let transport = FakeTransport::new(cx.executor());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
    });
    let (editor, cx) =
        cx.add_window_view(|window, cx| GraphQlEditor::new(graphql_request(), window, cx));
    editor.update(cx, |editor, cx| editor.set_variables_open(true, cx));
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

fn editors(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> [Bounds<Pixels>; 2] {
    cx.read(|cx| {
        let editor = editor.read(cx);
        [
            editor.query_input().read(cx).painted_bounds(),
            editor.variables_input().read(cx).painted_bounds(),
        ]
    })
    .map(|bounds| bounds.expect("the editor is painted"))
}

fn handle(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is painted"))
}

#[gpui::test]
fn test_query_sits_above_variables(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx);
    let [query, variables] = editors(&editor, cx);
    let rows = handle(cx, COLUMNS_HANDLE_SELECTOR);

    assert!(
        query.bottom() <= rows.top() + px(0.5) && rows.bottom() <= variables.top() + px(0.5),
        "Query, then the row handle, then Variables ({query:?}, {rows:?}, {variables:?})"
    );
    assert!(
        (query.left() - variables.left()).abs() <= px(1.),
        "the two editors share one column"
    );
    assert!(
        variables.size.height < query.size.height,
        "Variables is the shorter editor ({:?} vs {:?})",
        variables.size.height,
        query.size.height
    );
}

#[gpui::test]
fn test_rows_handle_resizes_variables_height(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx);
    let [_, variables_before] = editors(&editor, cx);
    let start = handle(cx, COLUMNS_HANDLE_SELECTOR).center();
    let target = point(start.x, start.y - px(60.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(start.x, start.y - px(30.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    let [query_after, variables_after] = editors(&editor, cx);
    assert!(
        variables_after.size.height > variables_before.size.height + px(40.),
        "dragging the row handle up gives Variables more height ({:?} -> {:?})",
        variables_before.size.height,
        variables_after.size.height
    );
    assert!(query_after.bottom() <= variables_after.top());
}

#[gpui::test]
fn test_graphql_tabs_use_their_own_split_default(cx: &mut TestAppContext) {
    let (_editor, cx) = open_editor(cx);
    let split = handle(cx, SPLIT_HANDLE_SELECTOR);

    let share = split.center().y / px(800.);
    assert!(
        (share - GRAPHQL_REQUEST_RESPONSE_DEFAULT).abs() < 0.02,
        "an untouched GraphQL tab opens at its own default ({share})"
    );
    let (rest, graphql) = cx.update(|_, cx| (PaneSplits::get(cx), GraphQlSplit::get(cx)));
    assert!(
        graphql.request_response > rest.request_response,
        "the GraphQL default gives the request pane more height than the REST one"
    );
}
