//! A gRPC response on screen (REQ-GRPC-05): the status code by name and number with a
//! success or error tone, the status message, the decoded `google.rpc.Status` details,
//! and the response headers and trailers as two tables.
//!
//! [`crate::ResponseView::set_grpc_response`] is the entry point. It reuses the HTTP
//! viewer whole rather than drawing a parallel one (board "GAP · gRPC editor", 25:2688):
//! the reply message goes through the Body tab as JSON — so Pretty/Raw/Hex, find, copy
//! and Save response all work on it — the header is the HTTP status line with the gRPC
//! pill label, and the Headers tab becomes "Metadata & trailers", two [`HeadersView`]
//! tables.
//!
//! `Decision:` the pill reads the code number then its name ("0 OK", "5 NOT_FOUND"), the
//! board's spelling, and draws in the tone of the HTTP status the gRPC code maps to
//! (`google.rpc.Code`'s documented HTTP mapping): OK is a 2xx, a caller's mistake a 4xx,
//! a server failure a 5xx. The name is always spelled out, so the tone is never the
//! only signal.

use gpui::{AnyElement, Entity};
use grpc_client::unary::GrpcResponse;
use http_engine::{Header, Response, ResponseBody};
use ui::prelude::*;

use crate::headers_view::HeadersView;
use crate::pretty::Formatter;

/// The debug key the status message renders under.
pub(crate) const GRPC_STATUS_MESSAGE_SELECTOR: &str = "grpc-status-message";

/// The debug key the decoded status details render under.
pub(crate) const GRPC_STATUS_DETAILS_SELECTOR: &str = "grpc-status-details";

/// The debug keys of the two metadata tables.
pub(crate) const GRPC_HEADERS_SELECTOR: &str = "grpc-metadata-headers";
pub(crate) const GRPC_TRAILERS_SELECTOR: &str = "grpc-metadata-trailers";

/// The Headers tab's title for a gRPC response (board 25:2688).
pub(crate) const METADATA_TAB_TITLE: &str = "Metadata & trailers";

/// The most of a server's status message the panel shows. The server controls this
/// text, so an unbounded one must not push the reply out of reach.
pub(crate) const MESSAGE_LIMIT: usize = 1024;

/// The most of the status details the panel formats and shows. Formatting runs on the
/// foreground when the response arrives, so it only ever sees this much.
pub(crate) const DETAILS_LIMIT: usize = 16 * 1024;

/// What follows a capped message or details, so the cut is never silent.
pub(crate) const TRUNCATED_MARKER: &str = "… (truncated)";

/// The HTTP status whose tone a gRPC code draws in — `google.rpc.Code`'s HTTP mapping.
/// An unknown code is a server failure: the server sent something no client knows.
pub(crate) fn http_equivalent(code: i32) -> u16 {
    match code {
        0 => 200,
        // CANCELLED: the client closed the request.
        1 => 499,
        3 | 9 | 11 => 400,
        5 => 404,
        6 | 10 => 409,
        7 => 403,
        8 => 429,
        12 => 501,
        14 => 503,
        4 => 504,
        16 => 401,
        _ => 500,
    }
}

/// `text` cut to at most `limit` bytes on a char boundary, or `None` when it fits.
fn capped(text: &str, limit: usize) -> Option<&str> {
    if text.len() <= limit {
        return None;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end)
}

fn with_marker(text: &str) -> SharedString {
    format!("{text}{TRUNCATED_MARKER}").into()
}

/// One gRPC status, precomputed into display text when the response arrives. No
/// `Debug`: the message and details are server text that may carry secrets.
#[derive(Clone)]
pub(crate) struct GrpcStatusSummary {
    pub(crate) pill_label: SharedString,
    pub(crate) message: Option<SharedString>,
    /// The `google.rpc.Status` details, pretty-printed; the raw text when it is not JSON
    /// or too long to format whole.
    pub(crate) details: Option<SharedString>,
}

impl GrpcStatusSummary {
    pub(crate) fn new(response: &GrpcResponse) -> Self {
        let status = &response.status;
        let message = match capped(&status.message, MESSAGE_LIMIT) {
            Some(head) => Some(with_marker(head)),
            None => (!status.message.is_empty()).then(|| status.message.clone().into()),
        };
        let details =
            status
                .details_json
                .as_deref()
                .map(|details| match capped(details, DETAILS_LIMIT) {
                    Some(head) => with_marker(head),
                    None => Formatter::Json
                        .format(details.as_bytes())
                        .unwrap_or_else(|_| details.to_owned())
                        .into(),
                });
        Self {
            pill_label: format!("{} {}", status.code, status.code_name).into(),
            message,
            details,
        }
    }

    /// Whether the Body tab has anything to say above the reply.
    pub(crate) fn has_panel(&self) -> bool {
        self.message.is_some() || self.details.is_some()
    }
}

/// The reply as the HTTP viewer's input: the message JSON as an `application/json` body,
/// the headers as they arrived, the call's duration as the total time. The status is
/// the gRPC code's HTTP equivalent, which sets the pill's tone.
pub(crate) fn as_http_response(response: &GrpcResponse) -> Response {
    let body = response
        .message_json
        .clone()
        .map(String::into_bytes)
        .unwrap_or_default();
    let mut http = Response::new(
        http_equivalent(response.status.code),
        response.status.code_name,
        ResponseBody::Bytes(body),
    );
    // The wire's `application/grpc` describes protobuf frames, not the decoded JSON shown
    // here, and the body view reads the first content-type: replace it, don't add one.
    http.headers = to_headers(&response.headers)
        .into_iter()
        .filter(|header| !header.name.eq_ignore_ascii_case("content-type"))
        .collect();
    http.headers
        .push(Header::new("content-type", "application/json"));
    http.timings.total = Some(response.elapsed);
    http
}

pub(crate) fn to_headers(pairs: &[(String, String)]) -> Vec<Header> {
    pairs
        .iter()
        .map(|(name, value)| Header::new(name.as_str(), value.as_str()))
        .collect()
}

/// The status message and decoded details above the reply in the Body tab. Server text
/// renders as plain labels, never markup; the panel scrolls past a bounded height so
/// the reply below stays reachable.
#[derive(IntoElement)]
pub(crate) struct GrpcStatusPanel {
    id: ElementId,
    summary: GrpcStatusSummary,
}

impl GrpcStatusPanel {
    pub(crate) fn new(base: &ElementId, summary: GrpcStatusSummary) -> Self {
        Self {
            id: crate::child_id(base, "grpc-status-panel"),
            summary,
        }
    }
}

impl RenderOnce for GrpcStatusPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let summary = self.summary;
        v_flex()
            .id(self.id)
            .w_full()
            .flex_none()
            .max_h(rems(12.))
            .overflow_y_scroll()
            .gap(DynamicSpacing::Base04.rems(cx))
            .p(DynamicSpacing::Base08.rems(cx))
            .border_1()
            .rounded_sm()
            .border_color(cx.theme().colors().border_variant)
            .bg(cx.theme().colors().panel_background)
            .when_some(summary.message, |panel, message| {
                panel.child(
                    h_flex()
                        .gap(DynamicSpacing::Base04.rems(cx))
                        .debug_selector(|| GRPC_STATUS_MESSAGE_SELECTOR.to_owned())
                        .child(
                            Label::new("Message")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .child(div().min_w_0().child(Label::new(message))),
                )
            })
            .when_some(summary.details, |panel, details| {
                panel.child(
                    v_flex()
                        .gap(DynamicSpacing::Base02.rems(cx))
                        .debug_selector(|| GRPC_STATUS_DETAILS_SELECTOR.to_owned())
                        .child(
                            Label::new("Status details")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .font_buffer(cx)
                                .text_ui_sm(cx)
                                .child(details),
                        ),
                )
            })
    }
}

/// The "Metadata & trailers" tab: the response headers and the trailers, each its own
/// table.
pub(crate) struct GrpcMetadata {
    pub(crate) headers: Entity<HeadersView>,
    pub(crate) trailers: Entity<HeadersView>,
}

impl GrpcMetadata {
    pub(crate) fn new(response: &GrpcResponse, cx: &mut App) -> Self {
        let table = |pairs: &[(String, String)], cx: &mut App| {
            let headers = to_headers(pairs);
            cx.new(|cx| {
                let mut view = HeadersView::new(cx);
                view.set_headers(&headers, cx);
                view
            })
        };
        Self {
            headers: table(&response.headers, cx),
            trailers: table(&response.trailers, cx),
        }
    }

    pub(crate) fn render(&self, cx: &App) -> AnyElement {
        let section = |title: &'static str, selector: &'static str, table: &Entity<HeadersView>| {
            v_flex()
                .flex_1()
                .min_h_0()
                .gap(DynamicSpacing::Base04.rems(cx))
                .debug_selector(move || selector.to_owned())
                .child(Label::new(title).size(LabelSize::Small).color(Color::Muted))
                .child(div().flex_1().min_h_0().child(table.clone()))
        };
        v_flex()
            .size_full()
            .min_h_0()
            .gap(DynamicSpacing::Base08.rems(cx))
            .child(section("Headers", GRPC_HEADERS_SELECTOR, &self.headers))
            .child(section("Trailers", GRPC_TRAILERS_SELECTOR, &self.trailers))
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "grpc_status_tests.rs"]
mod tests;
