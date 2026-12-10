//! What a control does, shown when the pointer rests on it.
//!
//! A [`Tooltip`] is both the data a component stores and the element that draws: the same
//! value renders inline in the story and, through [`Tooltip::builder`], behind GPUI's
//! hover tooltip. `for_action` reads the keybinding at hover time, so the hint always
//! matches the keymap. Every icon-only control carries one (REQ-UI-07).

use gpui::{
    Action, AnyView, App, AppContext, Context, ElementId, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, RenderOnce, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder,
};

use crate::color::Color;
use crate::components::key_binding::KeyBinding;
use crate::components::label::{Label, LabelSize};
use crate::elevation::StyledExt;
use crate::spacing::DynamicSpacing;
use crate::typography::StyledTypography;
use crate::units::px_to_rems;
use crate::v_flex;

/// The widest a tooltip grows before its text wraps: long values belong in the control
/// they describe, not in a balloon.
const MAX_WIDTH_PX: f32 = 320.;

/// Transparent space above a hover tooltip. GPUI anchors the tooltip one pixel from the
/// pointer, so without it the balloon is drawn over the control being hovered;
/// this clears the pointer's arrow and the lower half of a 40 px row.
const POINTER_CLEARANCE_PX: f32 = 24.;

/// Test hook: `VisualTestContext::debug_bounds` finds a shown tooltip under this key.
pub const TOOLTIP_SELECTOR: &str = "tooltip";

/// The factory a component stores to build its hover tooltip.
pub type TooltipBuilder = Box<dyn Fn(&mut Window, &mut App) -> AnyView>;

/// The message a control shows on hover: a title, an optional second line, and the keys
/// that run it.
#[derive(Clone, Debug)]
pub struct Tooltip {
    title: SharedString,
    meta: Option<SharedString>,
    key_hint: Option<KeyBinding>,
    /// Suppressed while the control's own popover is open ([`Self::hidden`]).
    hidden: bool,
}

impl Tooltip {
    /// A one-line tooltip.
    pub fn text(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            meta: None,
            key_hint: None,
            hidden: false,
        }
    }

    /// A tooltip with a second line: what the value is, or what will happen.
    pub fn with_meta(title: impl Into<SharedString>, meta: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            meta: Some(meta.into()),
            key_hint: None,
            hidden: false,
        }
    }

    /// A tooltip that also teaches the keybinding for `action`.
    pub fn for_action(title: impl Into<SharedString>, action: &dyn Action) -> Self {
        Self {
            title: title.into(),
            meta: None,
            key_hint: Some(KeyBinding::for_action(action)),
            hidden: false,
        }
    }

    /// Keep the hover balloon away while `hidden` — how a control hides its tooltip
    /// while its own popover is open: with the pointer resting on the anchor,
    /// the balloon would paint over the menu the pointer is really for.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// Whether the hover balloon should stay away. The button components honor this by
    /// attaching no hover tooltip at all, which is also what clears one already on
    /// screen (GPUI drops the active tooltip when its builder goes away).
    pub(crate) fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// The title, which icon-only controls use as their accessible label.
    pub fn title(&self) -> &SharedString {
        &self.title
    }

    /// Fold the full value of a truncated control into this tooltip, so the value is
    /// always readable (`references/components.md`: every truncated text carries its full
    /// value). The value becomes the meta line — "what the value is" — unless the title
    /// already reads it in full ("Save this request" on a "Save" button), where a second
    /// line would only repeat it. The key hint is kept.
    pub(crate) fn with_full_value(mut self, value: SharedString) -> Self {
        if !self.title.to_lowercase().contains(&value.to_lowercase()) {
            self.meta = Some(match self.meta {
                Some(meta) => format!("{value} — {meta}").into(),
                None => value,
            });
        }
        self
    }

    /// Draw it as a view, for GPUI's hover tooltip.
    pub fn into_any_view(self, cx: &mut App) -> AnyView {
        cx.new(|_| TooltipView(self)).into()
    }

    /// The [`TooltipBuilder`] a component stores.
    pub fn builder(self) -> TooltipBuilder {
        Box::new(move |_window, cx| self.clone().into_any_view(cx))
    }
}

/// Hides a control's tooltip once the control is pressed, until the
/// pointer leaves.
///
/// GPUI only clears a non-hoverable tooltip on mouse down when the pointer is outside the
/// tooltip's bounds, and our tooltip's transparent [`POINTER_CLEARANCE_PX`] band sits right
/// under the pointer — so a click kept the balloon on screen, drawn over whatever the
/// control just changed. Every button attaches its tooltip through here, so the fix holds
/// for all of them: a press drops the builder (which clears the active tooltip), and
/// leaving the control re-arms it.
pub(crate) struct PressDismissal {
    /// `None` while the tooltip is hidden: the state is then not read, so GPUI drops it
    /// and the tooltip is armed again once the control's popover closes.
    pressed: Option<gpui::Entity<bool>>,
    dismissed: bool,
}

impl PressDismissal {
    /// The press state of the control `id`, kept across frames while its tooltip is
    /// not `hidden`.
    pub(crate) fn new(id: &ElementId, hidden: bool, window: &mut Window, cx: &mut App) -> Self {
        if hidden {
            return Self {
                pressed: None,
                dismissed: false,
            };
        }
        let pressed = window.use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), "tooltip-pressed".into()),
            cx,
            |_, _| false,
        );
        let dismissed = *pressed.read(cx);
        Self {
            pressed: Some(pressed),
            dismissed,
        }
    }

    /// Attach `tooltip` to the control, unless it is hidden or was just pressed.
    pub(crate) fn attach<E>(self, element: E, tooltip: &Tooltip) -> E
    where
        E: StatefulInteractiveElement + FluentBuilder,
    {
        let Some(pressed) = self.pressed.filter(|_| !tooltip.is_hidden()) else {
            return element;
        };
        element
            .on_mouse_down(MouseButton::Left, {
                let pressed = pressed.clone();
                move |_, _, cx| set_pressed(&pressed, true, cx)
            })
            .on_hover(move |hovered, _, cx| {
                if !*hovered {
                    set_pressed(&pressed, false, cx);
                }
            })
            .when(!self.dismissed, |this| {
                this.tooltip(tooltip.clone().builder())
            })
    }
}

fn set_pressed(pressed: &gpui::Entity<bool>, value: bool, cx: &mut App) {
    pressed.update(cx, |pressed, cx| {
        if *pressed != value {
            *pressed = value;
            cx.notify();
        }
    });
}

/// The adapter GPUI's `AnyView` tooltip needs: [`Tooltip`] is a value, this is the view
/// that draws one.
struct TooltipView(Tooltip);

impl Render for TooltipView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .pt(px_to_rems(POINTER_CLEARANCE_PX))
            .child(self.0.clone().render(window, cx))
    }
}

impl RenderOnce for Tooltip {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut tooltip = v_flex()
            .debug_selector(|| TOOLTIP_SELECTOR.into())
            .elevation_2(cx)
            .font_ui(cx)
            .max_w(px_to_rems(MAX_WIDTH_PX))
            .px(DynamicSpacing::Base04.rems(cx))
            .py(DynamicSpacing::Base03.rems(cx))
            .gap(DynamicSpacing::Base01.rems(cx))
            .child(Label::new(self.title).size(LabelSize::Small));
        if let Some(meta) = self.meta {
            tooltip = tooltip.child(Label::new(meta).size(LabelSize::XSmall).color(Color::Muted));
        }
        if let Some(key_hint) = self.key_hint {
            tooltip = tooltip.child(key_hint);
        }
        tooltip
    }
}

#[cfg(test)]
#[path = "tooltip_press_tests.rs"]
mod press_tests;

#[cfg(test)]
#[path = "tooltip_full_value_tests.rs"]
mod full_value_tests;
