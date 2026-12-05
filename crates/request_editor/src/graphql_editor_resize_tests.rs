//! The GraphQL tab's partitions: the request and response sit in the shared
//! resizable split — so a short window never draws the response over the Query and
//! Variables editors — and the two editors sit in a resizable column split.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{
    AppContext, Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext,
    point, px, size,
};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test, press_key};
use workspace::PaneSplits;

use super::{COLUMNS_HANDLE_SELECTOR, GraphQlEditor};
use crate::response_split::SPLIT_HANDLE_SELECTOR;
use crate::send::set_http_client;

fn graphql_request() -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Users"),
        url: String::from("http://example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("query Users { users { id } }"),
        variables: String::from("{}"),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn open_editor(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
) -> (Entity<GraphQlEditor>, &mut VisualTestContext) {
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
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

fn handle(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is painted"))
}

/// The painted query and variables editors.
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

fn assert_editors_end_above_the_response(cx: &mut TestAppContext, width: f32, height: f32) {
    let (editor, cx) = open_editor(cx, width, height);
    let split = handle(cx, SPLIT_HANDLE_SELECTOR);
    for bounds in editors(&editor, cx) {
        assert!(
            bounds.bottom() <= split.top() + px(0.5),
            "at {width}×{height} the editors end above the response split \
             (editor bottom {:?}, handle top {:?})",
            bounds.bottom(),
            split.top()
        );
    }
}

#[gpui::test]
fn test_at_1280_by_800_the_response_never_overlaps_the_editors(cx: &mut TestAppContext) {
    assert_editors_end_above_the_response(cx, 1280., 800.);
}

#[gpui::test]
fn test_at_1000_by_600_the_response_never_overlaps_the_editors(cx: &mut TestAppContext) {
    assert_editors_end_above_the_response(cx, 1000., 600.);
}

#[gpui::test]
fn test_at_800_by_500_the_response_never_overlaps_the_editors(cx: &mut TestAppContext) {
    assert_editors_end_above_the_response(cx, 800., 500.);
}

#[gpui::test]
fn test_at_1267_by_400_the_response_never_overlaps_the_editors(cx: &mut TestAppContext) {
    assert_editors_end_above_the_response(cx, 1267., 400.);
}

#[gpui::test]
fn test_at_1267_by_400_the_editors_keep_a_usable_body(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx, 1267., 400.);
    for bounds in editors(&editor, cx) {
        assert!(
            bounds.size.height >= px(100.),
            "a short window leaves the editors a usable body, not a sliver ({:?})",
            bounds.size.height
        );
    }
}

#[gpui::test]
fn test_dragging_the_response_handle_moves_the_split(cx: &mut TestAppContext) {
    let (_editor, cx) = open_editor(cx, 1200., 800.);
    let before = handle(cx, SPLIT_HANDLE_SELECTOR);
    let start = before.center();
    let target = point(start.x, start.y + px(120.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(start.x, start.y + px(60.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    let after = handle(cx, SPLIT_HANDLE_SELECTOR);
    assert!(
        (after.center().y - target.y).abs() <= px(6.),
        "the handle follows the mouse ({:?} vs {:?})",
        after.center().y,
        target.y
    );
    let splits = cx.update(|_, cx| PaneSplits::get(cx));
    assert!(splits.request_response > 0.55);
}

#[gpui::test]
fn test_the_response_handle_clamps_at_eighty_percent(cx: &mut TestAppContext) {
    let (_editor, cx) = open_editor(cx, 1200., 800.);
    let start = handle(cx, SPLIT_HANDLE_SELECTOR).center();
    let target = point(start.x, px(799.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(start.x, start.y + px(40.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let splits = cx.update(|_, cx| PaneSplits::get(cx));
    assert_eq!(splits.request_response, 0.8);
}

#[gpui::test]
fn test_up_and_down_on_the_rows_handle_resize_the_editors(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx, 1200., 800.);
    let focus = cx.read(|cx| editor.read(cx).columns_focus.clone());
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
    let [query_before, _] = editors(&editor, cx);

    press_key(cx, "down");
    cx.run_until_parked();
    draw_window(cx);

    let [query_after, variables_after] = editors(&editor, cx);
    assert!(
        query_after.size.height > query_before.size.height,
        "Down heightens the Query editor"
    );
    assert!(
        query_after.bottom() <= variables_after.top(),
        "the editors never overlap"
    );
    let rows = handle(cx, COLUMNS_HANDLE_SELECTOR);
    assert!(rows.top() >= query_after.bottom() - px(0.5));
}
