//! A destructive confirmation that floats at the button that asked for it ("Clear all
//! 8 messages?" with a destructive answer and Cancel), instead of a row far from it.
//!
//! The owner keeps the state (whether it is open) and the two focus handles; this
//! component only draws. Place it with [`ConfirmPopover::anchor`] beside the trigger:
//! `div().relative().child(trigger).children(popover.map(|p| p.anchor(cx)))`. It hangs
//! from the trigger's trailing edge (the trigger sits at the end of a row), snapped to
//! the window so it never leaves it.
//!
//! Keyboard: the owner moves focus to Cancel when it opens (the safe answer) and back to
//! the trigger when it closes. Escape anywhere inside cancels and stops there; Enter
//! answers only through the focused button, so Enter on Cancel never clears. A mouse
//! press outside the popover cancels too.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClickEvent, ElementId, FocusHandle, IntoElement, KeyDownEvent,
    SharedString, Window, anchored, deferred, div, prelude::*,
};

use crate::components::behavior::Clickable as _;
use crate::components::button::{Button, ButtonSize, ButtonStyle, TintColor};
use crate::components::label::{Label, LabelSize};
use crate::elevation::StyledExt;
use crate::icons::{Icon, IconName, IconSize};
use crate::spacing::DynamicSpacing;
use crate::typography::StyledTypography;
use crate::units::px_to_rems;
use crate::{h_flex, v_flex};

/// The test hook on the popover surface.
pub const CONFIRM_POPOVER_SELECTOR: &str = "confirm-popover";

/// Widest the question wraps at, so a long count never stretches it across the window.
const MAX_WIDTH_PX: f32 = 320.;

type Answer = Rc<dyn Fn(&mut Window, &mut App)>;

/// See the module docs.
#[derive(IntoElement)]
pub struct ConfirmPopover {
    id: ElementId,
    message: SharedString,
    confirm_label: SharedString,
    confirm_focus: Option<FocusHandle>,
    cancel_focus: FocusHandle,
    on_confirm: Answer,
    on_cancel: Answer,
}

impl ConfirmPopover {
    pub fn new(
        id: impl Into<ElementId>,
        message: impl Into<SharedString>,
        confirm_label: impl Into<SharedString>,
        cancel_focus: FocusHandle,
        on_confirm: impl Fn(&mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            message: message.into(),
            confirm_label: confirm_label.into(),
            confirm_focus: None,
            cancel_focus,
            on_confirm: Rc::new(on_confirm),
            on_cancel: Rc::new(on_cancel),
        }
    }

    /// The destructive button's focus handle, when the owner needs to focus it.
    pub fn confirm_focus(mut self, focus: FocusHandle) -> Self {
        self.confirm_focus = Some(focus);
        self
    }

    /// The popover as a layer hung under the trigger's trailing edge; the trigger's
    /// wrapper must be `.relative()`.
    pub fn anchor(self, cx: &App) -> AnyElement {
        div()
            .absolute()
            .top_full()
            .right_0()
            .child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                        .child(self),
                )
                .with_priority(1),
            )
            .into_any_element()
    }
}

fn child_id(base: &ElementId, name: &'static str) -> ElementId {
    ElementId::from((base.clone(), SharedString::new_static(name)))
}

impl RenderOnce for ConfirmPopover {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let on_escape = self.on_cancel.clone();
        let on_outside = self.on_cancel.clone();
        let on_cancel = self.on_cancel;
        let on_confirm = self.on_confirm;
        let confirm = Button::new(child_id(&self.id, "confirm"), self.confirm_label)
            .size(ButtonSize::Medium)
            .style(ButtonStyle::Tinted(TintColor::Error))
            .start_icon(Icon::new(IconName::Trash).size(IconSize::Small))
            .on_click(move |_: &ClickEvent, window, cx| on_confirm(window, cx));
        let confirm = match self.confirm_focus {
            Some(focus) => confirm.focus_handle(focus),
            None => confirm,
        };
        v_flex()
            .id(self.id.clone())
            .debug_selector(|| CONFIRM_POPOVER_SELECTOR.to_owned())
            .font_ui(cx)
            .elevation_2(cx)
            .occlude()
            .rounded_sm()
            .max_w(px_to_rems(MAX_WIDTH_PX))
            .mt(DynamicSpacing::Base02.rems(cx))
            .p(DynamicSpacing::Base06.rems(cx))
            .gap(DynamicSpacing::Base06.rems(cx))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    on_escape(window, cx);
                }
            })
            .on_mouse_down_out(move |_, window, cx| on_outside(window, cx))
            .child(Label::new(self.message).size(LabelSize::Small))
            .child(
                h_flex()
                    .justify_end()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .child(
                        Button::new(child_id(&self.id, "cancel"), "Cancel")
                            .size(ButtonSize::Medium)
                            .style(ButtonStyle::Subtle)
                            .focus_handle(self.cancel_focus)
                            .on_click(move |_: &ClickEvent, window, cx| on_cancel(window, cx)),
                    )
                    .child(confirm),
            )
    }
}

#[cfg(test)]
#[path = "confirm_popover_tests.rs"]
mod tests;
