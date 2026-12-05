//! REQ-GRPC-05: a gRPC response shows its status by number and name in a success or
//! error tone, the status message and decoded details, and its headers and trailers as
//! two separate tables under "Metadata & trailers".

use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use grpc_client::unary::{GrpcResponse, GrpcStatus};
use http_engine::{Response, ResponseBody, TransportError};
use ui::test_support::{draw_window, init_test};

use super::{
    DETAILS_LIMIT, GRPC_HEADERS_SELECTOR, GRPC_STATUS_DETAILS_SELECTOR,
    GRPC_STATUS_MESSAGE_SELECTOR, GRPC_TRAILERS_SELECTOR, GrpcStatusSummary, MESSAGE_LIMIT,
    TRUNCATED_MARKER, as_http_response, http_equivalent,
};
use crate::ResponseView;
use crate::status_line::{status_pill_selector, status_pill_tone_selector};

fn response(code: i32, code_name: &'static str, message: &str) -> GrpcResponse {
    GrpcResponse {
        message_json: (code == 0).then(|| r#"{"orders":[{"id":"ord_1042"}]}"#.to_owned()),
        status: GrpcStatus {
            code_name,
            code,
            message: message.to_owned(),
            details_json: None,
        },
        headers: vec![("content-type".to_owned(), "application/grpc".to_owned())],
        trailers: vec![
            ("grpc-status".to_owned(), code.to_string()),
            ("x-trace-id".to_owned(), "trace-example".to_owned()),
        ],
        elapsed: Duration::from_millis(42),
    }
}

fn show(
    cx: &mut TestAppContext,
    response: GrpcResponse,
) -> (Entity<ResponseView>, &mut VisualTestContext) {
    cx.update(init_test);
    let (view, cx) = cx.add_window_view(|_, cx| ResponseView::new(cx));
    view.update(cx, |view, cx| view.set_grpc_response(response, cx));
    cx.run_until_parked();
    draw_window(cx);
    (view, cx)
}

fn shown(cx: &mut VisualTestContext, selector: String) -> bool {
    cx.debug_bounds(selector.leak()).is_some()
}

fn tone_shown(cx: &mut VisualTestContext, status: u16) -> bool {
    let color = cx.update(|_, cx| ui::http_status_color(status, cx));
    shown(cx, status_pill_tone_selector(status, color))
}

#[test]
fn every_grpc_code_maps_to_its_documented_http_status() {
    let expected: [(i32, u16); 17] = [
        (0, 200),
        (1, 499),
        (2, 500),
        (3, 400),
        (4, 504),
        (5, 404),
        (6, 409),
        (7, 403),
        (8, 429),
        (9, 400),
        (10, 409),
        (11, 400),
        (12, 501),
        (13, 500),
        (14, 503),
        (15, 500),
        (16, 401),
    ];
    for (code, http) in expected {
        assert_eq!(http_equivalent(code), http, "code {code}");
    }
    assert_eq!(
        http_equivalent(17),
        500,
        "an unknown code is a server failure"
    );
    assert_eq!(http_equivalent(-1), 500);
}

#[test]
fn the_grpc_content_type_is_replaced_by_json() {
    let http = as_http_response(&response(0, "OK", ""));
    let content_types: Vec<&str> = http
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("content-type"))
        .map(|header| header.value.as_str())
        .collect();
    assert_eq!(content_types, vec!["application/json"]);
}

#[gpui::test]
fn ok_status_shows_name_and_zero_in_the_success_tone(cx: &mut TestAppContext) {
    let (_view, cx) = show(cx, response(0, "OK", ""));
    assert!(
        shown(cx, status_pill_selector("0 OK")),
        "the pill reads 0 OK"
    );
    assert!(tone_shown(cx, 200), "OK draws in the success tone");
    assert!(
        !shown(cx, GRPC_STATUS_MESSAGE_SELECTOR.to_owned())
            && !shown(cx, GRPC_STATUS_DETAILS_SELECTOR.to_owned()),
        "an empty message and no details draw no panel"
    );
}

#[gpui::test]
fn a_grpc_reply_is_pretty_printed_as_json(cx: &mut TestAppContext) {
    let (view, cx) = show(cx, response(0, "OK", ""));
    let (lines, spans) = view.read_with(cx, |view, cx| {
        let body = view.body.read(cx);
        (body.shown_lines().len(), body.syntax_spans().len())
    });
    assert!(lines > 1, "Pretty formats the reply over several lines");
    assert!(spans > 0, "Pretty highlights the reply as JSON");
}

#[gpui::test]
fn error_status_shows_message_and_details(cx: &mut TestAppContext) {
    let mut failed = response(5, "NOT_FOUND", "order ord_1042 not found");
    failed.status.details_json = Some(
        r#"[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"ORDER_MISSING"}]"#
            .to_owned(),
    );
    let (view, cx) = show(cx, failed);
    assert!(shown(cx, status_pill_selector("5 NOT_FOUND")));
    assert!(
        tone_shown(cx, 404),
        "NOT_FOUND draws in the client-error tone"
    );
    assert!(shown(cx, GRPC_STATUS_MESSAGE_SELECTOR.to_owned()));
    assert!(shown(cx, GRPC_STATUS_DETAILS_SELECTOR.to_owned()));
    let details = view.read_with(cx, |view, _| {
        view.grpc
            .as_ref()
            .and_then(|grpc| grpc.summary.details.clone())
            .map(|details| details.to_string())
            .unwrap_or_default()
    });
    assert!(details.contains("google.rpc.ErrorInfo"), "{details}");
    assert!(
        details.contains('\n'),
        "details are pretty-printed: {details}"
    );
}

#[test]
fn details_that_are_not_json_show_as_they_arrived() {
    let mut failed = response(13, "INTERNAL", "boom");
    failed.status.details_json = Some("not { json".to_owned());
    let summary = GrpcStatusSummary::new(&failed);
    assert_eq!(summary.details.as_deref(), Some("not { json"));
}

#[test]
fn an_overlong_message_and_details_are_capped_with_a_marker() {
    let mut failed = response(13, "INTERNAL", &"m".repeat(MESSAGE_LIMIT * 4));
    failed.status.details_json = Some(format!("\"{}\"", "d".repeat(DETAILS_LIMIT * 4)));
    let summary = GrpcStatusSummary::new(&failed);
    let message = summary.message.map(|m| m.to_string()).unwrap_or_default();
    let details = summary.details.map(|d| d.to_string()).unwrap_or_default();
    assert!(message.ends_with(TRUNCATED_MARKER), "{}", message.len());
    assert!(message.len() <= MESSAGE_LIMIT + TRUNCATED_MARKER.len());
    assert!(details.ends_with(TRUNCATED_MARKER), "{}", details.len());
    assert!(details.len() <= DETAILS_LIMIT + TRUNCATED_MARKER.len());
}

#[test]
fn an_empty_message_draws_no_panel() {
    let summary = GrpcStatusSummary::new(&response(5, "NOT_FOUND", ""));
    assert!(summary.message.is_none());
    assert!(!summary.has_panel());
}

#[gpui::test]
fn metadata_tab_is_titled_and_counts_headers_and_trailers(cx: &mut TestAppContext) {
    let (view, cx) = show(cx, response(0, "OK", ""));
    let labels = cx.update(|_, cx| view.read(cx).tab_bar.read(cx).accessible_labels());
    assert_eq!(
        labels
            .get(crate::HEADERS_TAB)
            .map(|label| label.to_string()),
        Some("Metadata & trailers, 3".to_owned()),
        "1 header and 2 trailers"
    );
}

#[gpui::test]
fn trailers_listed_separately_from_headers(cx: &mut TestAppContext) {
    let (view, cx) = show(cx, response(0, "OK", ""));
    view.update(cx, |view, cx| {
        view.selected_tab = crate::HEADERS_TAB;
        cx.notify();
    });
    draw_window(cx);
    assert!(shown(cx, GRPC_HEADERS_SELECTOR.to_owned()));
    assert!(shown(cx, GRPC_TRAILERS_SELECTOR.to_owned()));

    let (headers, trailers) = view.read_with(cx, |view, cx| {
        let names = |table: &Entity<crate::HeadersView>| -> Vec<String> {
            table
                .read(cx)
                .rows()
                .iter()
                .map(|row| row.name.to_string())
                .collect()
        };
        let grpc = view.grpc.as_ref().map(|grpc| &grpc.metadata);
        (
            grpc.map(|metadata| names(&metadata.headers)),
            grpc.map(|metadata| names(&metadata.trailers)),
        )
    });
    assert_eq!(headers, Some(vec!["content-type".to_owned()]));
    assert_eq!(
        trailers,
        Some(vec!["grpc-status".to_owned(), "x-trace-id".to_owned()])
    );
}

#[gpui::test]
fn the_grpc_view_is_cleared_by_every_other_outcome(cx: &mut TestAppContext) {
    let (view, cx) = show(cx, response(0, "OK", ""));
    view.update(cx, |view, cx| {
        view.set_response(
            Response::new(200, "OK", ResponseBody::Bytes(Vec::new())),
            cx,
        );
        assert!(view.grpc.is_none(), "an HTTP response clears it");
        view.set_grpc_response(response(0, "OK", ""), cx);
        view.set_error(
            TransportError::Timeout {
                after: Duration::from_secs(1),
            },
            cx,
        );
        assert!(view.grpc.is_none(), "a failed send clears it");
        view.set_grpc_response(response(0, "OK", ""), cx);
        view.clear(cx);
        assert!(view.grpc.is_none(), "clearing the region clears it");
    });
}
