//! A GraphQL response's `errors[]` is parsed on a background task (REQ-GQL-05). Whatever
//! replaces that response before the parse lands — another response, a failure, a
//! cleared region, or the next GraphQL response with no errors — must win: the stale
//! parse never puts the old errors back on screen.

use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{Response, ResponseBody, TransportError};
use ui::test_support::{draw_window, init_test};

use crate::ResponseView;
use crate::graphql_errors::GRAPHQL_ERRORS_SELECTOR;

const WITH_ERRORS: &[u8] = br#"{ "errors": [{ "message": "stale failure" }], "data": null }"#;
const WITHOUT_ERRORS: &[u8] = br#"{ "data": { "user": { "name": "Ada Example" } } }"#;

fn response(body: &[u8]) -> Response {
    Response::new(200, "OK", ResponseBody::Bytes(body.to_vec()))
}

fn graphql_view(cx: &mut TestAppContext) -> (Entity<ResponseView>, &mut VisualTestContext) {
    cx.update(init_test);
    let (view, cx) = cx.add_window_view(|_, cx| ResponseView::new(cx));
    view.update(cx, |view, cx| {
        view.set_response_with_protocol(
            response(WITH_ERRORS),
            Some(http_engine::graphql::PROTOCOL),
            cx,
        )
    });
    (view, cx)
}

fn assert_no_panel(view: &Entity<ResponseView>, cx: &mut VisualTestContext, why: &str) {
    cx.run_until_parked();
    draw_window(cx);
    let held = view.read_with(cx, |view, _| view.graphql_errors.is_some());
    assert!(!held, "{why}: no errors held");
    assert!(
        cx.debug_bounds(GRAPHQL_ERRORS_SELECTOR).is_none(),
        "{why}: no errors panel on screen"
    );
}

#[gpui::test]
fn a_plain_response_replacing_a_pending_graphql_parse_shows_no_stale_errors(
    cx: &mut TestAppContext,
) {
    let (view, cx) = graphql_view(cx);
    view.update(cx, |view, cx| view.set_response(response(WITH_ERRORS), cx));
    assert_no_panel(&view, cx, "set_response before the parse landed");
}

#[gpui::test]
fn a_failure_replacing_a_pending_graphql_parse_shows_no_stale_errors(cx: &mut TestAppContext) {
    let (view, cx) = graphql_view(cx);
    view.update(cx, |view, cx| {
        view.set_error(
            TransportError::Dns {
                host: String::from("api.example.test"),
            },
            cx,
        )
    });
    assert_no_panel(&view, cx, "set_error before the parse landed");
}

#[gpui::test]
fn clearing_before_a_pending_graphql_parse_lands_shows_no_stale_errors(cx: &mut TestAppContext) {
    let (view, cx) = graphql_view(cx);
    view.update(cx, |view, cx| view.clear(cx));
    assert_no_panel(&view, cx, "clear before the parse landed");
}

#[gpui::test]
fn a_second_graphql_response_without_errors_shows_no_panel(cx: &mut TestAppContext) {
    let (view, cx) = graphql_view(cx);
    view.update(cx, |view, cx| {
        view.set_response_with_protocol(
            response(WITHOUT_ERRORS),
            Some(http_engine::graphql::PROTOCOL),
            cx,
        )
    });
    assert_no_panel(
        &view,
        cx,
        "back-to-back GraphQL responses, the second clean",
    );
}
