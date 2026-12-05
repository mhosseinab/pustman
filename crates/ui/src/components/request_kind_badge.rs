//! The request-type badge a request row starts with — the collections tree's and the
//! History list's: an HTTP request's method in its method colour, or the
//! short name of the protocol it speaks (`GQL` for GraphQL), the way Postman's sidebar
//! and History mark a row.
//!
//! One mapping from a request's kind to its label, accessible name and colour
//! ([`RequestKind`]) and one fixed column ([`REQUEST_KIND_COLUMN_PX`]) wide enough for
//! every label, so names and targets line up down a list and a badge never runs into
//! the text after it. The label is short; the full name ("DELETE request", "GraphQL
//! request") is the badge's accessible label and its tooltip — the colour only repeats
//! what the text says (REQ-NFR-06).
//!
//! `Decision:` the long verbs are shortened the way Postman's sidebar shortens them
//! (`DELETE` → `DEL`, `OPTIONS` → `OPT`), which keeps the column at five monospace
//! characters; the design reference names no GraphQL mark, so GraphQL reads `GQL` in its
//! own theme token (`status.request_graphql`). A custom HTTP method longer than the
//! column is cut with an ellipsis and named in full by the label and tooltip.

use gpui::{
    App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use theme::ActiveTheme;

use crate::color::{Color, method_color};
use crate::components::tooltip::Tooltip;
use crate::spacing::DynamicSpacing;
use crate::typography::{StyledTypography, TextSize};
use crate::units::px_to_rems;

/// The badge column's width at the default scale: five characters of the content font
/// at [`TextSize::XSmall`], plus the gap that keeps the badge off the name after it.
pub const REQUEST_KIND_COLUMN_PX: f32 = 42.;

/// The badge's height, from the Figma Components page's `RequestKindBadge` set (16 px).
const REQUEST_KIND_BADGE_HEIGHT_PX: f32 = 16.;

/// What kind of request a row is, as its badge names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestKind {
    /// An HTTP request, by its method token (`GET`, `POST`, a custom one).
    Http(SharedString),
    GraphQl,
    WebSocket,
    SocketIo,
    Grpc,
    /// A kind this build does not name, by the tag its file carries.
    Other(SharedString),
}

impl RequestKind {
    /// The kind a row's tag names: a request file's `type` tag (`graphql`, `websocket`,
    /// `socketio`, `grpc`), or — for an HTTP request — its method token.
    pub fn from_tag(tag: &str) -> Self {
        match tag {
            "graphql" => Self::GraphQl,
            "websocket" => Self::WebSocket,
            "socketio" => Self::SocketIo,
            "grpc" => Self::Grpc,
            "http" => Self::Http(SharedString::new_static("HTTP")),
            _ if is_method_token(tag) => Self::Http(SharedString::from(tag.to_owned())),
            other => Self::Other(SharedString::from(other.to_owned())),
        }
    }

    /// The kind of a History row: its `protocol` column, and for an `http` row the
    /// method it was sent with.
    pub fn from_history(protocol: &str, method: &str) -> Self {
        match protocol {
            "http" => Self::Http(SharedString::from(method.to_owned())),
            other => Self::from_tag(other),
        }
    }

    /// What the badge shows.
    pub fn label(&self) -> SharedString {
        match self {
            Self::Http(method) => match method.as_ref() {
                "DELETE" => SharedString::new_static("DEL"),
                "OPTIONS" => SharedString::new_static("OPT"),
                _ => method.clone(),
            },
            Self::GraphQl => SharedString::new_static("GQL"),
            Self::WebSocket => SharedString::new_static("WS"),
            Self::SocketIo => SharedString::new_static("SIO"),
            Self::Grpc => SharedString::new_static("gRPC"),
            Self::Other(tag) => tag.clone(),
        }
    }

    /// The badge's accessible label and tooltip: the kind in full words.
    pub fn accessible_label(&self) -> SharedString {
        match self {
            Self::Http(method) => format!("{method} request").into(),
            Self::GraphQl => SharedString::new_static("GraphQL request"),
            Self::WebSocket => SharedString::new_static("WebSocket request"),
            Self::SocketIo => SharedString::new_static("Socket.IO request"),
            Self::Grpc => SharedString::new_static("gRPC request"),
            Self::Other(tag) => format!("{tag} request").into(),
        }
    }

    /// The colour the label draws in: the method's token, the protocol's token, muted
    /// text for a kind with no token of its own (the non-HTTP protocols share `method_options`).
    pub fn color(&self, cx: &App) -> Color {
        match self {
            Self::Http(method) => method_color(method, cx),
            Self::GraphQl => Color::Custom(cx.theme().status().request_graphql),
            // Figma draws the non-HTTP protocols in the `method/options` colour.
            Self::WebSocket | Self::SocketIo | Self::Grpc => {
                Color::Custom(cx.theme().status().method_options)
            }
            Self::Other(_) => Color::Muted,
        }
    }
}

/// Whether `tag` reads as an HTTP method token: method tokens are upper case, the file
/// `type` tags lower case.
fn is_method_token(tag: &str) -> bool {
    !tag.is_empty()
        && tag
            .chars()
            .all(|character| character.is_ascii_uppercase() || character == '-' || character == '_')
}

/// A request row's type badge in its fixed column.
#[derive(Clone, Debug, IntoElement)]
pub struct RequestKindBadge {
    id: ElementId,
    kind: RequestKind,
}

impl RequestKindBadge {
    /// A badge for `kind`; `id` is the row's stable id for the badge, which is also its
    /// test selector.
    pub fn new(id: impl Into<ElementId>, kind: RequestKind) -> Self {
        Self {
            id: id.into(),
            kind,
        }
    }
}

impl RenderOnce for RequestKindBadge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, kind } = self;
        let selector = id.to_string();
        let accessible = kind.accessible_label();
        let tooltip = accessible.clone();
        div()
            .id(id)
            .debug_selector(move || selector)
            .aria_label(accessible)
            .flex_none()
            .w(px_to_rems(REQUEST_KIND_COLUMN_PX))
            .min_w_0()
            .h(px_to_rems(REQUEST_KIND_BADGE_HEIGHT_PX))
            .flex()
            .items_center()
            .pr(DynamicSpacing::Base04.rems(cx))
            .overflow_hidden()
            .font_buffer(cx)
            .font_weight(FontWeight::BOLD)
            .text_size(TextSize::XSmall.rems(cx))
            .text_color(kind.color(cx).color(cx))
            .truncate()
            .tooltip(move |_window, cx| Tooltip::text(tooltip.clone()).into_any_view(cx))
            .child(kind.label())
    }
}

#[cfg(test)]
#[path = "request_kind_badge_tests.rs"]
mod tests;
