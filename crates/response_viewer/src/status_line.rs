//! The response header above the response body (REQ-RESP-01): the "Response" title,
//! the status as a pill and the total time and body size as labelled meta beside it —
//! the Response header the blueprint shows (`docs/design/workbench_blueprint.svg`).
//!
//! The pill draws in the HTTP class's own hue from the theme's status tokens — one hue
//! per class, never a literal — and the code always spells the class out, so meaning is
//! never colour-only. The texts are computed in [`StatusLine::new`] when the response
//! arrives, never in `render`, and draw with tabular numbers so the row does not jitter
//! between responses.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, FontFeatures, Hsla};
use http_engine::ResponseBody;
use pustman_actions::response::SaveBody;
use ui::prelude::*;

use crate::child_id;

/// What the time and size metrics show when the transport could not measure them: an em
/// dash, never a guess (ADR-0003).
const UNMEASURED: &str = "—";

/// The heading over the response facts — the blueprint's Response header
/// (`docs/design/workbench_blueprint.svg`). The colour is named explicitly: a
/// [`Headline`] with no colour of its own inherits its container's text colour, and this
/// row sets none (`response_viewer.rs` #266).
const RESPONSE_HEADER: &str = "Response";
const RESPONSE_HEADER_COLOR: Color = Color::Default;

/// The debug key the heading renders under — the test hook that lets
/// `VisualTestContext::debug_bounds` prove it is on screen (the `error_panel.rs`
/// pattern). It is derived from the rendered text, so the key and the label cannot
/// drift apart.
fn response_header_selector(title: &str) -> String {
    format!("response-header-{title}")
}

/// The debug key the status pill renders under (see [`response_header_selector`]),
/// derived from the pill's rendered label — code and reason, as the user reads them.
pub(crate) fn status_pill_selector(label: &str) -> String {
    format!("status-pill-{label}")
}

/// The debug key one labelled metric renders under (see [`response_header_selector`]),
/// derived from the rendered label and value — "Time"/"184 ms", "Size"/"244 B".
pub(crate) fn status_pill_tone_selector(status: u16, color: Hsla) -> String {
    format!("status-pill-tone-{status}-{color:?}")
}

pub(crate) fn status_meta_selector(label: &str, value: &str) -> String {
    format!("status-meta-{label}-{value}")
}

/// The status line: one response's facts, precomputed into display text.
#[derive(Clone, Debug, IntoElement)]
pub struct StatusLine {
    id: ElementId,
    status: u16,
    reason: SharedString,
    time_text: SharedString,
    size_text: SharedString,
    /// The pill's text when it is not "{status} {reason}" — a gRPC call's
    /// "5 NOT_FOUND", drawn in the tone of the HTTP status it maps to.
    pill_label: Option<SharedString>,
}

impl StatusLine {
    /// The status line for one response, identified like every interactive component —
    /// by the caller's stable id, so two viewers in one frame never share element ids.
    /// `total` is the duration of the whole exchange and `body_size` the body's byte
    /// count, both as the transport measured them.
    pub fn new(
        id: impl Into<ElementId>,
        status: u16,
        reason: impl Into<SharedString>,
        total: Option<Duration>,
        body_size: Option<u64>,
    ) -> Self {
        Self {
            id: id.into(),
            status,
            reason: reason.into(),
            time_text: format_duration(total).into(),
            size_text: format_size(body_size).into(),
            pill_label: None,
        }
    }

    /// This line with `label` on the pill in place of "{status} {reason}".
    pub(crate) fn with_pill_label(mut self, label: impl Into<SharedString>) -> Self {
        self.pill_label = Some(label.into());
        self
    }

    /// The body's measured byte count, fed back when a streamed body's read learns it
    /// after the response arrived: [`body_size`] cannot know a
    /// [`ResponseBody::File`]'s length without touching the disk, so the Size metric
    /// starts unmeasured and the load that measures it updates the precomputed text
    /// here.
    pub fn set_body_size(&mut self, body_size: u64) {
        self.size_text = format_size(Some(body_size)).into();
    }

    /// The exchange's duration, fed back when it is known only after the response
    /// arrived: an event stream's lasts until it closes.
    pub fn set_total(&mut self, total: Duration) {
        self.time_text = format_duration(Some(total)).into();
    }
}

impl RenderOnce for StatusLine {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pill_label = self
            .pill_label
            .unwrap_or_else(|| format!("{} {}", self.status, self.reason).into());
        h_flex()
            .w_full()
            .items_center()
            .gap(DynamicSpacing::Base10.rems(cx))
            .px(DynamicSpacing::Base08.rems(cx))
            .py(DynamicSpacing::Base06.rems(cx))
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                div()
                    .debug_selector(|| response_header_selector(RESPONSE_HEADER))
                    .child(
                        Headline::new(RESPONSE_HEADER)
                            .size(HeadlineSize::Small)
                            .color(RESPONSE_HEADER_COLOR),
                    ),
            )
            .child(status_pill(
                child_id(&self.id, "status"),
                pill_label,
                self.status,
                cx,
            ))
            .child(metric(
                child_id(&self.id, "time"),
                "Time",
                self.time_text,
                "Total time",
                cx,
            ))
            .child(separator_dot())
            .child(metric(
                child_id(&self.id, "size"),
                "Size",
                self.size_text,
                "Body size",
                cx,
            ))
            .child(div().flex_1())
            .child(save_response_button(child_id(&self.id, "save-response")))
    }
}

/// The mockup's dot between the time and the size: a muted middle dot in the label
/// font, so it scales with the text and needs no colour of its own.
fn separator_dot() -> impl IntoElement {
    Label::new("·").size(LabelSize::Small).color(Color::Muted)
}

/// The debug selector on the header's "Save response" control.
pub(crate) const SAVE_RESPONSE_SELECTOR: &str = "response-save";

/// "Save response" at the header's right end: `response::SaveBody` (REQ-RESP-07), the
/// same action as its key binding, dispatched from inside the viewer so its handler
/// answers. A tab stop like every button; its tooltip names the binding.
fn save_response_button(id: ElementId) -> impl IntoElement {
    div()
        .debug_selector(|| SAVE_RESPONSE_SELECTOR.to_owned())
        .child(
            Button::new(id, "Save response")
                .style(ButtonStyle::Subtle)
                .start_icon(Icon::new(IconName::Download).size(IconSize::Small))
                .tooltip(Tooltip::for_action(
                    "Save the response body to a file",
                    &SaveBody,
                ))
                .on_click(|_event, window, cx| window.dispatch_action(Box::new(SaveBody), cx)),
        )
}

/// The color a status code draws in — [`ui::http_status_color`], the pill's own rule.
#[cfg(test)]
fn status_class_color(status: u16, cx: &App) -> Hsla {
    ui::http_status_color(status, cx)
}

/// The body's byte count, when it is known without touching the disk. A streamed body
/// ([`ResponseBody::File`]) is measured by the load that reads it, so its size stays
/// unknown until then — never guessed.
pub(crate) fn body_size(body: &ResponseBody) -> Option<u64> {
    match body {
        ResponseBody::Bytes(bytes) => u64::try_from(bytes.len()).ok(),
        ResponseBody::Spilled { total_len, .. } => Some(*total_len),
        ResponseBody::File { .. } | ResponseBody::EventStream(_) => None,
    }
}

/// The status as the blueprint's pill (`docs/design/workbench_blueprint.svg`, "200 OK"),
/// drawn by [`ui::StatusPill`] (the Figma `StatusPill`). The wrapper carries this
/// viewer's test hooks: the label and the tone the pill's text is drawn in, keyed by the
/// colour itself, so a test reads back the colour the pill was given.
fn status_pill(
    id: ElementId,
    label: impl Into<SharedString>,
    status: u16,
    cx: &App,
) -> impl IntoElement {
    let label: SharedString = label.into();
    let selector = status_pill_selector(&label);
    let code_color = ui::http_status_color(status, cx);
    div().min_w_0().debug_selector(move || selector).child(
        div()
            .min_w_0()
            .debug_selector(move || status_pill_tone_selector(status, code_color))
            .child(StatusPill::new(id, status, label)),
    )
}

/// One labelled metric — "Time 184 ms" or "Size 244 B" — with the full fact in its
/// tooltip. The label stays visible: a bare number pinned to the far right edge never
/// says what it measured.
fn metric(
    id: ElementId,
    label: &'static str,
    value: SharedString,
    what: &'static str,
    cx: &App,
) -> impl IntoElement {
    let selector = status_meta_selector(label, &value);
    h_flex()
        .id(id)
        .items_center()
        .gap(DynamicSpacing::Base04.rems(cx))
        .font_ui(cx)
        .text_ui_sm(cx)
        .font_features(tabular_numbers())
        .tooltip(Tooltip::text(what).builder())
        .debug_selector(move || selector)
        .child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
        .child(
            Label::new(value)
                .size(LabelSize::Small)
                .color(Color::Default),
        )
}

/// Tabular figures for the time and size metrics, so their digits line up and the row
/// does not jitter between responses.
fn tabular_numbers() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".to_string(), 1)]))
}

/// A duration as the response shows it: milliseconds under a second, seconds above one,
/// minutes and seconds for anything over a minute. The status line's times, the Timeline
/// tab's rows, the Console rows and the History rows show one shape — the shared `ui`
/// pair — with this pane's "unmeasured" text standing in where nothing was measured
///.
pub(crate) fn format_duration(total: Option<Duration>) -> String {
    total.map_or_else(|| UNMEASURED.to_owned(), ui::format_duration)
}

/// A byte count as the status line shows it, one decimal above a byte ("1.4 KB", board
/// 20:6509) —
/// [`format_duration`]'s size twin, from the same shared pair.
pub(crate) fn format_size(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| UNMEASURED.to_owned(), ui::format_size)
}

#[cfg(test)]
#[path = "status_line_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "response_header_tests.rs"]
mod response_header_tests;

#[cfg(test)]
#[path = "response_area_tests.rs"]
mod response_area_tests;

#[cfg(test)]
#[path = "status_line_size_short_tests.rs"]
mod size_short_tests;
