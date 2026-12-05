//! Shared set-up for the GraphQL editor's redesign tests (Figma 110:8333): a GraphQL tab
//! in a workspace window, optionally with the Countries schema fetched.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{
    AppContext, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, px, size,
};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use crate::graphql_editor::GraphQlEditor;
use crate::send::set_http_client;

pub(crate) const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");

/// A GraphQL request for the Countries test server with `query` and `variables`.
pub(crate) fn countries_request(query: &str, variables: &str) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: String::from("https://countries.example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: query.to_string(),
        variables: variables.to_string(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

/// Open `request` in a 1280×800 workspace window whose transport answers with
/// `transport`; nothing is fetched yet.
pub(crate) fn open_request<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    request: GraphQlRequest,
) -> (Entity<GraphQlEditor>, &'a mut VisualTestContext) {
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
    cx.simulate_resize(size(px(1280.), px(800.)));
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
    draw_window(cx);
    (editor, cx)
}

/// Open `request` and fetch the Countries schema for it.
pub(crate) fn open_with_schema(
    cx: &mut TestAppContext,
    request: GraphQlRequest,
) -> (Entity<GraphQlEditor>, &mut VisualTestContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (editor, cx) = open_request(cx, &transport, request);
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    settle(cx);
    (editor, cx)
}

/// Run every task, then paint.
pub(crate) fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    draw_window(cx);
}

/// Let the validation debounce pass, then settle.
pub(crate) fn settle_validation(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(crate::graphql_diagnostics::VALIDATION_DEBOUNCE * 2);
    settle(cx);
}

/// Press `keys` and settle.
pub(crate) fn press(cx: &mut VisualTestContext, keys: &str) {
    press_key(cx, keys);
    settle(cx);
}

/// The painted bounds of `selector`; panics when it is not painted.
pub(crate) fn bounds_of(cx: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
    let selector: &'static str = selector.leak();
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is painted"))
}

/// Whether `selector` is painted.
pub(crate) fn painted(cx: &mut VisualTestContext, selector: &str) -> bool {
    let selector: &'static str = selector.to_string().leak();
    cx.debug_bounds(selector).is_some()
}

/// Click the centre of `selector` and settle.
pub(crate) fn click(cx: &mut VisualTestContext, selector: String) {
    let bounds = bounds_of(cx, selector);
    cx.simulate_click(bounds.center(), Modifiers::none());
    settle(cx);
}
