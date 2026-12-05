//! The request-type badge: one mapping from a row's kind to the label, the
//! accessible label and the colour token, and one column every label fits in.

use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};
use theme::ActiveTheme;

use super::{REQUEST_KIND_COLUMN_PX, RequestKind, RequestKindBadge};
use crate::color::Color;
use crate::test_support::{draw_window, init_test};
use crate::typography::{StyledTypography, TextSize};
use crate::units::px_to_rems;
use crate::{h_flex, v_flex};

/// Every label a row can show today, the WebSocket, Socket.IO and gRPC kinds included.
fn every_kind() -> Vec<RequestKind> {
    let mut kinds: Vec<RequestKind> = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]
        .into_iter()
        .map(RequestKind::from_tag)
        .collect();
    kinds.extend(
        ["graphql", "websocket", "socketio", "grpc"]
            .into_iter()
            .map(RequestKind::from_tag),
    );
    kinds
}

#[test]
fn test_a_row_kind_maps_to_its_label_and_accessible_label() {
    let cases = [
        (RequestKind::from_tag("GET"), "GET", "GET request"),
        (RequestKind::from_tag("POST"), "POST", "POST request"),
        (RequestKind::from_tag("DELETE"), "DEL", "DELETE request"),
        (RequestKind::from_tag("OPTIONS"), "OPT", "OPTIONS request"),
        (RequestKind::from_tag("graphql"), "GQL", "GraphQL request"),
        (
            RequestKind::from_tag("websocket"),
            "WS",
            "WebSocket request",
        ),
        (
            RequestKind::from_tag("socketio"),
            "SIO",
            "Socket.IO request",
        ),
        (RequestKind::from_tag("grpc"), "gRPC", "gRPC request"),
        (RequestKind::from_tag("mqtt"), "mqtt", "mqtt request"),
    ];
    for (kind, label, accessible) in cases {
        assert_eq!(kind.label().as_ref(), label, "{kind:?}'s label");
        assert_eq!(
            kind.accessible_label().as_ref(),
            accessible,
            "{kind:?}'s accessible label"
        );
    }
}

#[test]
fn test_a_history_row_reads_its_kind_from_its_protocol_before_its_method() {
    assert_eq!(
        RequestKind::from_history("http", "GET"),
        RequestKind::from_tag("GET")
    );
    assert_eq!(
        RequestKind::from_history("graphql", "POST"),
        RequestKind::GraphQl,
        "a GraphQL send goes out as POST but is a GraphQL row"
    );
}

#[gpui::test]
fn test_methods_take_their_method_token_and_graphql_its_own(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx: &mut App| {
        let status = cx.theme().status();
        assert_eq!(
            RequestKind::from_tag("GET").color(cx),
            Color::Custom(status.method_get)
        );
        assert_eq!(
            RequestKind::from_tag("DELETE").color(cx),
            Color::Custom(status.method_delete)
        );
        assert_eq!(
            RequestKind::GraphQl.color(cx),
            Color::Custom(status.request_graphql)
        );
        assert_ne!(
            status.request_graphql, status.method_post,
            "a GraphQL row (sent as POST) is told apart from a POST row"
        );
    });
}

/// Each label drawn twice: in its badge, and unconstrained beside it to measure the
/// width the text wants.
struct Gallery;

impl Render for Gallery {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().children(every_kind().into_iter().enumerate().map(|(index, kind)| {
            let natural = format!("natural-{index}");
            let label = kind.label();
            h_flex()
                .child(RequestKindBadge::new(format!("badge-{index}"), kind))
                .child(
                    div()
                        .debug_selector(move || natural)
                        .flex_none()
                        .font_buffer(cx)
                        .text_size(TextSize::XSmall.rems(cx))
                        .whitespace_nowrap()
                        .child(label),
                )
        }))
    }
}

#[gpui::test]
fn test_every_label_fits_the_fixed_column_and_never_reaches_the_name(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_gallery, cx) = cx.add_window_view(|_, _| Gallery);
    draw_window(cx);

    let column =
        cx.update(|window, _| px_to_rems(REQUEST_KIND_COLUMN_PX).to_pixels(window.rem_size()));
    for (index, kind) in every_kind().into_iter().enumerate() {
        let badge = cx
            .debug_bounds(format!("badge-{index}").leak())
            .expect("the badge is drawn");
        let natural = cx
            .debug_bounds(format!("natural-{index}").leak())
            .expect("the measuring label is drawn");
        assert_eq!(
            badge.size.width, column,
            "{kind:?}: one width for every badge"
        );
        assert!(natural.size.width > px(0.), "the text measures");
        assert!(
            natural.size.width < column,
            "{kind:?}: its label ({:?}) fits the column ({column:?}) with room to spare",
            natural.size.width
        );
    }
}
