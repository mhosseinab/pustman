//! REQ-GQL-05: a GraphQL response's `errors[]` shows in its own panel above the body —
//! even under HTTP 200 — with each error's message, dotted path and line:column, while
//! the partial `data` still renders below.

use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{Response, ResponseBody};
use ui::test_support::{draw_window, init_test};

use super::{
    GRAPHQL_ERROR_DETAIL_SELECTORS, GRAPHQL_ERROR_MESSAGE_SELECTORS, GRAPHQL_ERRORS_SELECTOR,
    MAX_MESSAGE_CHARS, MAX_SHOWN_ERRORS, parse_errors,
};
use crate::{BODY_PANE_SELECTOR, ResponseView};

const ERRORS_AND_DATA: &str = r#"{
  "errors": [
    {
      "message": "Cannot query field \"emial\" on type \"User\".",
      "locations": [{ "line": 3, "column": 5 }],
      "path": ["user", "friends", 0, "emial"]
    }
  ],
  "data": { "user": { "name": "Ada Example" } }
}"#;

fn show_graphql<'a>(
    cx: &'a mut TestAppContext,
    body: &str,
    protocol: Option<&'static str>,
) -> (Entity<ResponseView>, &'a mut VisualTestContext) {
    cx.update(init_test);
    let (view, cx) = cx.add_window_view(|_, cx| ResponseView::new(cx));
    let response = Response::new(200, "OK", ResponseBody::Bytes(body.as_bytes().to_vec()));
    view.update(cx, |view, cx| {
        view.set_response_with_protocol(response, protocol, cx)
    });
    cx.run_until_parked();
    draw_window(cx);
    (view, cx)
}

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.debug_bounds(selector).is_some()
}

#[gpui::test]
fn errors_shown_on_http_200(cx: &mut TestAppContext) {
    let (view, cx) = show_graphql(cx, ERRORS_AND_DATA, Some(http_engine::graphql::PROTOCOL));

    assert!(
        shown(cx, GRAPHQL_ERRORS_SELECTOR),
        "a 200 response carrying errors[] shows the errors panel"
    );
    assert!(
        shown(cx, GRAPHQL_ERROR_MESSAGE_SELECTORS[0])
            && shown(cx, GRAPHQL_ERROR_DETAIL_SELECTORS[0]),
        "the error's message and its path/location line are on screen"
    );
    let first = view.read_with(cx, |view, _| {
        view.graphql_errors
            .as_ref()
            .and_then(|errors| errors.shown.first().cloned())
            .expect("one error on screen")
    });
    assert_eq!(
        first.message.as_ref(),
        "Cannot query field \"emial\" on type \"User\".",
        "the error's message reads as the server wrote it"
    );
    assert_eq!(
        first.detail.as_ref(),
        "Path user.friends.0.emial · Line 3:5",
        "the path is joined with dots and the location reads line:column"
    );
}

#[gpui::test]
fn partial_data_still_rendered(cx: &mut TestAppContext) {
    let (view, cx) = show_graphql(cx, ERRORS_AND_DATA, Some(http_engine::graphql::PROTOCOL));

    assert!(shown(cx, GRAPHQL_ERRORS_SELECTOR));
    assert!(
        shown(cx, BODY_PANE_SELECTOR),
        "the body pane stays on screen under the errors panel"
    );
    let panel = cx
        .debug_bounds(GRAPHQL_ERRORS_SELECTOR)
        .expect("errors panel bounds");
    let body = cx.debug_bounds(BODY_PANE_SELECTOR).expect("body bounds");
    assert!(
        panel.bottom() <= body.top(),
        "the errors sit above the data: panel {panel:?}, body {body:?}"
    );
    let has_data = view.read_with(cx, |view, cx| {
        view.body
            .read(cx)
            .lines()
            .iter()
            .any(|line| line.contains("Ada Example"))
    });
    assert!(has_data, "the partial data renders in the body");
}

#[gpui::test]
fn no_errors_hides_panel(cx: &mut TestAppContext) {
    let (view, cx) = show_graphql(
        cx,
        r#"{ "data": { "user": { "name": "Ada Example" } } }"#,
        Some(http_engine::graphql::PROTOCOL),
    );
    assert!(
        !shown(cx, GRAPHQL_ERRORS_SELECTOR),
        "a response with no errors[] has no errors panel"
    );

    // An empty array is no errors either.
    let response = Response::new(
        200,
        "OK",
        ResponseBody::Bytes(br#"{ "errors": [], "data": null }"#.to_vec()),
    );
    view.update(cx, |view, cx| {
        view.set_response_with_protocol(response, Some(http_engine::graphql::PROTOCOL), cx)
    });
    cx.run_until_parked();
    draw_window(cx);
    assert!(!shown(cx, GRAPHQL_ERRORS_SELECTOR));

    // A plain HTTP response that happens to carry an `errors` key is not GraphQL.
    let response = Response::new(200, "OK", ResponseBody::Bytes(ERRORS_AND_DATA.into()));
    view.update(cx, |view, cx| view.set_response(response, cx));
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        !shown(cx, GRAPHQL_ERRORS_SELECTOR),
        "only GraphQL responses get the panel"
    );

    // Server data is capped: a flood of long errors lists the first few, cut short.
    let long = "x".repeat(MAX_MESSAGE_CHARS * 2);
    let errors = (0..MAX_SHOWN_ERRORS + 7)
        .map(|_| serde_json::json!({ "message": long }))
        .collect::<Vec<_>>();
    let body = serde_json::to_vec(&serde_json::json!({ "errors": errors })).expect("json");
    let parsed = parse_errors(&body).expect("errors parsed");
    assert_eq!(parsed.shown.len(), MAX_SHOWN_ERRORS);
    assert_eq!(parsed.more, 7);
    assert!(parsed.shown.iter().all(|error| {
        error.message.chars().count() == MAX_MESSAGE_CHARS + 1 && error.message.ends_with('…')
    }));
}
