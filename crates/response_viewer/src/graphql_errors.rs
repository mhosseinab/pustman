//! The GraphQL errors panel (REQ-GQL-05): a GraphQL server answers a failed or partly
//! failed operation with an `errors[]` array, usually under HTTP 200. The response
//! viewer lifts that array out of the body into its own warning callout above the body,
//! so the failure is not buried in the JSON — and the partial `data` still shows below.
//!
//! The array is server data: [`parse_errors`] runs once when the response arrives (off
//! the foreground thread, by [`crate::ResponseView`]), keeps at most
//! [`MAX_SHOWN_ERRORS`] entries, cuts each message at [`MAX_MESSAGE_CHARS`], and the
//! panel renders the texts as plain labels — never as markup.
//!
//! `Decision:` [`crate::ResponseView::set_response_with_protocol`] is the GraphQL entry
//! point; plain [`crate::ResponseView::set_response`] never shows this panel. Every path
//! that puts a GraphQL response on screen — the GraphQL editor's Send (which owns
//! that wiring) and reopening a GraphQL entry from History — must call it with
//! [`http_engine::graphql::PROTOCOL`].

use serde::Deserialize;
use serde_json::Value;
use ui::prelude::*;

use crate::child_id;

/// How many errors the panel lists; the rest are counted in an "N more" line. A server
/// may answer with thousands, and the panel sits above the body it must not push away.
pub const MAX_SHOWN_ERRORS: usize = 5;

/// How many characters of one error's message the panel shows; longer ones end in `…`.
pub(crate) const MAX_MESSAGE_CHARS: usize = 300;

/// The debug key the panel renders under — the test hook that lets
/// `VisualTestContext::debug_bounds` prove the panel is (not) on screen.
pub const GRAPHQL_ERRORS_SELECTOR: &str = "graphql-errors-panel";

/// The panel's tallest extent: with [`MAX_SHOWN_ERRORS`] long messages it scrolls
/// instead of squeezing the body below it to nothing.
const PANEL_MAX_HEIGHT_REMS: f32 = 12.;

/// The debug keys the shown errors' messages render under, by their position in the
/// list. A test reads what the message says from the view's parsed errors.
pub const GRAPHQL_ERROR_MESSAGE_SELECTORS: [&str; MAX_SHOWN_ERRORS] = [
    "graphql-error-message-0",
    "graphql-error-message-1",
    "graphql-error-message-2",
    "graphql-error-message-3",
    "graphql-error-message-4",
];

/// The debug keys the shown errors' path/location lines render under, by position.
pub const GRAPHQL_ERROR_DETAIL_SELECTORS: [&str; MAX_SHOWN_ERRORS] = [
    "graphql-error-detail-0",
    "graphql-error-detail-1",
    "graphql-error-detail-2",
    "graphql-error-detail-3",
    "graphql-error-detail-4",
];

/// One error as the panel shows it, its texts computed once when the body was parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphQlError {
    /// The message, cut at [`MAX_MESSAGE_CHARS`].
    pub message: SharedString,
    /// "Path user.friends.0 · Line 3:5, 7:1" — empty when the error names neither.
    pub detail: SharedString,
}

/// The `errors[]` of one GraphQL response: the first [`MAX_SHOWN_ERRORS`] and how many
/// more there were.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphQlErrors {
    pub shown: Vec<GraphQlError>,
    pub more: usize,
}

impl GraphQlErrors {
    fn total(&self) -> usize {
        self.shown.len() + self.more
    }
}

/// The parts of a GraphQL response body this module reads. Everything is optional and
/// loosely typed: a server that bends the spec still gets its errors shown.
#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    errors: Option<Vec<Value>>,
}

/// The errors in a GraphQL response body, or `None` when the body is not JSON, has no
/// `errors` array, or the array is empty — then there is no panel.
pub(crate) fn parse_errors(body: &[u8]) -> Option<GraphQlErrors> {
    let envelope: Envelope = serde_json::from_slice(body).ok()?;
    let errors = envelope.errors?;
    if errors.is_empty() {
        return None;
    }
    let more = errors.len().saturating_sub(MAX_SHOWN_ERRORS);
    let shown = errors
        .iter()
        .take(MAX_SHOWN_ERRORS)
        .map(GraphQlError::from_value)
        .collect();
    Some(GraphQlErrors { shown, more })
}

impl GraphQlError {
    fn from_value(error: &Value) -> Self {
        let message = match error.get("message") {
            Some(Value::String(message)) => cap_message(message),
            Some(other) if !other.is_null() => cap_message(&other.to_string()),
            _ => String::from("(no message)"),
        };
        let path = error
            .get("path")
            .and_then(Value::as_array)
            .map(|segments| {
                segments
                    .iter()
                    .map(|segment| match segment {
                        Value::String(name) => name.clone(),
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(".")
            })
            .filter(|path| !path.is_empty());
        let locations = error
            .get("locations")
            .and_then(Value::as_array)
            .map(|locations| {
                locations
                    .iter()
                    .filter_map(|location| {
                        let line = location.get("line")?.as_u64()?;
                        let column = location.get("column")?.as_u64()?;
                        Some(format!("{line}:{column}"))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|locations| !locations.is_empty());
        let detail = match (path, locations) {
            (Some(path), Some(locations)) => format!("Path {path} · Line {locations}"),
            (Some(path), None) => format!("Path {path}"),
            (None, Some(locations)) => format!("Line {locations}"),
            (None, None) => String::new(),
        };
        Self {
            message: message.into(),
            detail: cap_message(&detail).into(),
        }
    }
}

/// `text` cut at [`MAX_MESSAGE_CHARS`] characters (never inside a character), with `…`
/// marking the cut.
fn cap_message(text: &str) -> String {
    match text.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

/// The callout listing a response's GraphQL errors, warning-tinted: the operation ran
/// and answered, but not cleanly.
#[derive(Clone, Debug, IntoElement)]
pub(crate) struct GraphQlErrorsPanel {
    /// The panel's scroll region identity, derived from the hosting view's id so two
    /// viewers in one frame never share it.
    id: ElementId,
    errors: std::sync::Arc<GraphQlErrors>,
}

impl GraphQlErrorsPanel {
    pub fn new(id: impl Into<ElementId>, errors: std::sync::Arc<GraphQlErrors>) -> Self {
        Self {
            id: id.into(),
            errors,
        }
    }
}

impl RenderOnce for GraphQlErrorsPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let severity = Severity::Warning;
        let total = self.errors.total();
        let title = if total == 1 {
            String::from("GraphQL error")
        } else {
            format!("{total} GraphQL errors")
        };
        let more = self.errors.more;
        v_flex()
            .id(child_id(&self.id, "graphql-errors"))
            .debug_selector(|| GRAPHQL_ERRORS_SELECTOR.to_owned())
            .w_full()
            .flex_none()
            .max_h(rems(PANEL_MAX_HEIGHT_REMS))
            .overflow_y_scroll()
            .gap(DynamicSpacing::Base03.rems(cx))
            .px(DynamicSpacing::Base04.rems(cx))
            .py(DynamicSpacing::Base03.rems(cx))
            .rounded_md()
            .border_1()
            .bg(severity.background(cx))
            .border_color(severity.border(cx))
            .text_color(severity.color(cx))
            .child(
                h_flex()
                    .items_center()
                    .gap(DynamicSpacing::Base03.rems(cx))
                    .child(Icon::new(IconName::TriangleAlert).size(IconSize::Small))
                    .child(Label::new(title).size(LabelSize::Small)),
            )
            // Capped at `MAX_SHOWN_ERRORS` when parsed, so a plain child list is bounded.
            .children(self.errors.shown.iter().enumerate().map(|(index, error)| {
                let message_selector = GRAPHQL_ERROR_MESSAGE_SELECTORS.get(index).copied();
                let detail_selector = GRAPHQL_ERROR_DETAIL_SELECTORS.get(index).copied();
                // Message and detail wrap rather than truncate: they are why the
                // operation failed and must be readable without a tooltip.
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .when_some(message_selector, |row, key| {
                                row.debug_selector(move || key.to_owned())
                            })
                            .child(Label::new(error.message.clone())),
                    )
                    .when(!error.detail.is_empty(), |row| {
                        row.child(
                            div()
                                .min_w_0()
                                .when_some(detail_selector, |row, key| {
                                    row.debug_selector(move || key.to_owned())
                                })
                                .child(Label::new(error.detail.clone()).size(LabelSize::Small)),
                        )
                    })
            }))
            .when(more > 0, |panel| {
                panel.child(
                    Label::new(format!("{more} more — the full list is in the body below"))
                        .size(LabelSize::Small),
                )
            })
    }
}

#[cfg(test)]
#[path = "graphql_errors_tests.rs"]
mod tests;
