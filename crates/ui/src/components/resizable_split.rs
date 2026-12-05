//! Two panes and a draggable, focusable handle between them.
//!
//! The split owns no state: its owner keeps the fraction the first pane takes and a
//! [`FocusHandle`] for the handle, and stores whatever [`ResizableSplit::on_resize`]
//! reports. Every path (drag, keys) reports an already clamped fraction, so neither pane
//! collapses below [`MIN_SPLIT_FRACTION`] of the split. Both panes clip their content,
//! so a short window never lets one pane draw over the other.

use std::rc::Rc;

use gpui::{App, DragMoveEvent, Empty, EntityId, KeyDownEvent, Role, Window, relative};

use crate::prelude::*;

/// The share of the split the first pane opens at.
pub const DEFAULT_SPLIT_FRACTION: f32 = 0.5;

/// The smallest and largest share the first pane may take (human decision: 20–80 %).
pub const MIN_SPLIT_FRACTION: f32 = 0.2;
pub const MAX_SPLIT_FRACTION: f32 = 0.8;

/// How far one arrow press moves the handle (human decision: 5 %).
pub const SPLIT_KEYBOARD_STEP: f32 = 0.05;

/// Clamp a requested fraction into the range a split allows. A non-finite value (a
/// corrupt saved layout) falls back to the default.
pub fn clamp_split_fraction(fraction: f32) -> f32 {
    if fraction.is_finite() {
        fraction.clamp(MIN_SPLIT_FRACTION, MAX_SPLIT_FRACTION)
    } else {
        DEFAULT_SPLIT_FRACTION
    }
}

/// Which way the panes are stacked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    /// First pane on top, second below; the handle moves with Up and Down.
    Vertical,
    /// First pane left, second right; the handle moves with Left and Right.
    Horizontal,
}

impl SplitAxis {
    /// The fraction one key press asks for, or `None` for a key this axis ignores.
    pub fn fraction_after_key(self, key: &str, current: f32) -> Option<f32> {
        let step = match (self, key) {
            (SplitAxis::Vertical, "up") | (SplitAxis::Horizontal, "left") => -SPLIT_KEYBOARD_STEP,
            (SplitAxis::Vertical, "down") | (SplitAxis::Horizontal, "right") => SPLIT_KEYBOARD_STEP,
            _ => return None,
        };
        Some(clamp_split_fraction(current + step))
    }

    fn cursor(self) -> CursorStyle {
        match self {
            SplitAxis::Vertical => CursorStyle::ResizeUpDown,
            SplitAxis::Horizontal => CursorStyle::ResizeLeftRight,
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            SplitAxis::Vertical => {
                "Drag to resize — or press Up and Down while this handle has focus"
            }
            SplitAxis::Horizontal => {
                "Drag to resize — or press Left and Right while this handle has focus"
            }
        }
    }
}

/// The drag a handle starts. It names its owner and split, so the move listeners of
/// every other split ignore it.
#[derive(Debug)]
pub struct SplitDrag {
    owner: EntityId,
    key: &'static str,
}

type ResizeHandler = Rc<dyn Fn(&f32, &mut Window, &mut App)>;

/// A two-pane split with a resize handle; see the module docs.
#[derive(IntoElement)]
pub struct ResizableSplit {
    owner: EntityId,
    key: &'static str,
    handle_id: ElementId,
    axis: SplitAxis,
    fraction: f32,
    focus: FocusHandle,
    label: SharedString,
    first: AnyElement,
    second: AnyElement,
    line_selector: Option<&'static str>,
    min_first: Rems,
    min_second: Rems,
    on_resize: Option<ResizeHandler>,
}

impl ResizableSplit {
    /// A split owned by entity `owner`; `key` tells its splits apart and is the
    /// handle's test selector. `handle_id` must be unique per frame.
    pub fn new(
        owner: EntityId,
        key: &'static str,
        handle_id: impl Into<ElementId>,
        axis: SplitAxis,
        fraction: f32,
        focus: &FocusHandle,
    ) -> Self {
        Self {
            owner,
            key,
            handle_id: handle_id.into(),
            axis,
            fraction: clamp_split_fraction(fraction),
            focus: focus.clone(),
            label: SharedString::new_static("Resize the panes"),
            first: Empty.into_any_element(),
            second: Empty.into_any_element(),
            line_selector: None,
            min_first: Rems(0.),
            min_second: Rems(0.),
            on_resize: None,
        }
    }

    /// The handle's accessible name.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    /// The pane before the handle (top or left).
    pub fn first(mut self, element: impl IntoElement) -> Self {
        self.first = element.into_any_element();
        self
    }

    /// The pane after the handle (bottom or right).
    pub fn second(mut self, element: impl IntoElement) -> Self {
        self.second = element.into_any_element();
        self
    }

    /// The smallest the first pane may be, whatever the fraction: room for its chrome
    /// and a usable body. It wins over [`Self::min_second`] when both cannot fit.
    pub fn min_first(mut self, size: Rems) -> Self {
        self.min_first = size;
        self
    }

    /// The smallest the second pane is drawn while the split has room for both.
    pub fn min_second(mut self, size: Rems) -> Self {
        self.min_second = size;
        self
    }

    /// A test selector for the 1 px line drawn inside the handle.
    pub fn line_selector(mut self, selector: &'static str) -> Self {
        self.line_selector = Some(selector);
        self
    }

    /// Called with the new, clamped fraction on every drag move and arrow press.
    pub fn on_resize(mut self, handler: impl Fn(&f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_resize = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ResizableSplit {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors();
        let axis = self.axis;
        let owner = self.owner;
        let key = self.key;
        let line_selector = self.line_selector;
        let pane = |element: AnyElement| {
            div()
                .flex()
                .flex_col()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .child(element)
        };
        // The fraction is a flex basis, not a fixed size: the first pane shrinks toward
        // the second's minimum, never below its own, and when the split is too short for
        // both minimums the second pane yields (it is clipped at the far edge).
        let (min_first, min_second) = (self.min_first, self.min_second);
        let first = pane(self.first)
            .flex_shrink(1.)
            .flex_basis(relative(self.fraction))
            .map(|this| match axis {
                SplitAxis::Vertical => this.w_full().min_h(min_first),
                SplitAxis::Horizontal => this.h_full().min_w(min_first),
            });
        let second = pane(self.second)
            .flex_shrink(1.)
            .flex_basis(relative(1. - self.fraction))
            .map(|this| match axis {
                SplitAxis::Vertical => this.w_full().min_h(min_second),
                SplitAxis::Horizontal => this.h_full().min_w(min_second),
            });
        let line = div()
            .when_some(line_selector, |this, selector| {
                this.debug_selector(move || selector.to_owned())
            })
            .bg(colors.border)
            .group_hover(key, |style| style.bg(colors.border_focused));
        let line = match axis {
            SplitAxis::Vertical => line.h(px_to_rems(1.)).w_full(),
            SplitAxis::Horizontal => line.w(px_to_rems(1.)).h_full(),
        };
        let on_key = self.on_resize.clone();
        let fraction = self.fraction;
        let handle = div()
            .id(self.handle_id)
            .debug_selector(move || key.to_owned())
            .track_focus(&self.focus)
            .group(key)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .map(|this| match axis {
                SplitAxis::Vertical => this.h(DynamicSpacing::Base08.rems(cx)).w_full(),
                SplitAxis::Horizontal => this.w(DynamicSpacing::Base08.rems(cx)).h_full(),
            })
            .cursor(axis.cursor())
            .focus_visible(|style| style.bg(colors.border_focused))
            .child(line)
            .role(Role::Splitter)
            .aria_label(self.label)
            .tooltip(Tooltip::text(SharedString::new_static(axis.tooltip())).builder())
            .on_drag(SplitDrag { owner, key }, |_, _, _, cx| cx.new(|_| Empty))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let Some(next) = axis.fraction_after_key(event.keystroke.key.as_str(), fraction)
                else {
                    return;
                };
                if let Some(handler) = &on_key {
                    handler(&next, window, cx);
                }
                cx.stop_propagation();
            });
        let on_drag = self.on_resize;
        let container = match axis {
            SplitAxis::Vertical => div().flex().flex_col(),
            SplitAxis::Horizontal => div().flex().flex_row(),
        };
        container
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            // The move listener sits on the split, so the drag's bounds are the split's:
            // the fraction is where the mouse sits inside it.
            .on_drag_move::<SplitDrag>(move |event: &DragMoveEvent<SplitDrag>, window, cx| {
                let drag = event.drag(cx);
                if drag.owner != owner || drag.key != key {
                    return;
                }
                cx.set_active_drag_cursor_style(axis.cursor(), window);
                let (offset, length) = match axis {
                    SplitAxis::Vertical => (
                        event.event.position.y - event.bounds.origin.y,
                        event.bounds.size.height,
                    ),
                    SplitAxis::Horizontal => (
                        event.event.position.x - event.bounds.origin.x,
                        event.bounds.size.width,
                    ),
                };
                if length <= px(0.) {
                    return;
                }
                if let Some(handler) = &on_drag {
                    handler(&clamp_split_fraction(offset / length), window, cx);
                }
            })
            .child(first)
            .child(handle)
            .child(second)
    }
}

#[cfg(test)]
#[path = "resizable_split_tests.rs"]
mod tests;
