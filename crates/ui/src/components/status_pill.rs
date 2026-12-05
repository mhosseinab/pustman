//! An HTTP status as a pill ("200 OK"): code and reason in the class hue on the outcome's
//! severity surface — the Figma Components page's `StatusPill` set (node 6:215): 20 px
//! tall, 8 px across and 1 px down, fully rounded, 12 px Medium text.
//!
//! The code is always part of the label, so the class is never colour-only. The label
//! truncates with the full text in its tooltip: the reason phrase arrives from the wire.

use gpui::{
    App, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
};
use theme::ActiveTheme;

use crate::color::Severity;
use crate::components::label::{Label, LabelSize};
use crate::components::tooltip::Tooltip;
use crate::h_flex;
use crate::spacing::DynamicSpacing;
use crate::typography::StyledTypography;
use crate::units::px_to_rems;

/// The pill's height, from the Figma `StatusPill` set (6:215).
const STATUS_PILL_HEIGHT_PX: f32 = 20.;

/// The color a status code draws in: one `status.http_*` token per HTTP class. A code
/// outside the five classes — never sent by a conforming server — draws in plain text.
pub fn http_status_color(status: u16, cx: &App) -> Hsla {
    let status_colors = cx.theme().status();
    match status {
        100..=199 => status_colors.http_informational,
        200..=299 => status_colors.http_success,
        300..=399 => status_colors.http_redirect,
        400..=499 => status_colors.http_client_error,
        500..=599 => status_colors.http_server_error,
        _ => cx.theme().colors().text,
    }
}

/// The severity family the pill's surface draws from. 2xx–5xx each mean the outcome
/// their severity names; a 1xx carries no outcome yet, so its pill is neutral.
pub fn http_status_severity(status: u16) -> Option<Severity> {
    match status {
        200..=299 => Some(Severity::Success),
        300..=399 => Some(Severity::Info),
        400..=499 => Some(Severity::Warning),
        500..=599 => Some(Severity::Error),
        _ => None,
    }
}

/// The pill for one HTTP status.
#[derive(Clone, Debug, IntoElement)]
pub struct StatusPill {
    id: ElementId,
    status: u16,
    label: SharedString,
}

impl StatusPill {
    /// A pill for `status` reading `label` (the code and reason, "200 OK").
    pub fn new(id: impl Into<ElementId>, status: u16, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            status,
            label: label.into(),
        }
    }
}

impl RenderOnce for StatusPill {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, status, label } = self;
        let colors = cx.theme().colors();
        let tooltip_label = label.clone();
        h_flex()
            .id(id)
            .font_ui(cx)
            .min_w_0()
            .h(px_to_rems(STATUS_PILL_HEIGHT_PX))
            .items_center()
            .px(DynamicSpacing::Base08.rems(cx))
            .py(DynamicSpacing::Base01.rems(cx))
            .rounded_full()
            .border_1()
            .text_color(http_status_color(status, cx))
            .map(|this| match http_status_severity(status) {
                Some(severity) => this
                    .bg(severity.background(cx))
                    .border_color(severity.border(cx)),
                None => this
                    .bg(colors.element_background)
                    .border_color(colors.border_variant),
            })
            .tooltip(Tooltip::text(tooltip_label).builder())
            .aria_label(label.clone())
            .child(
                Label::new(label)
                    .size(LabelSize::Small)
                    .weight(FontWeight::MEDIUM)
                    .truncate(),
            )
    }
}

#[cfg(test)]
#[path = "status_pill_tests.rs"]
mod tests;
