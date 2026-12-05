//! Resizing a dock (REQ-UI-01/04): a handle on the dock's inner edge that drags
//! with the mouse and, focused, moves with the arrow keys; and the window-relative clamp
//! that makes a dock yield to the center pane when the window is small.
//!
//! The stored [`Dock::size_px`] is what the user chose and what is persisted; what is
//! drawn is that size clamped to the room the window leaves, recomputed every frame, so
//! a window grown back restores the chosen size.

use gpui::{DragMoveEvent, Empty, EntityId, KeyDownEvent, Role};
use ui::prelude::*;

use crate::dock::{Dock, DockPosition, MIN_DOCK_SIZE_PX, RAIL_WIDTH_PX};

/// How much of the window the center pane keeps before the sidebar yields: room for the
/// URL row and a usable editor.
pub(crate) const MIN_CENTER_WIDTH_PX: f32 = 420.;

/// How much height the title bar, status bar and the editor above the console keep
/// before the console yields.
pub(crate) const MIN_CENTER_HEIGHT_PX: f32 = 260.;

/// Below this window width (design px) the shell is compact: the title-bar search
/// shrinks to its icon and status-bar controls drop their key hints, so nothing clips.
pub const COMPACT_WINDOW_WIDTH_PX: f32 = 960.;

/// The narrowest sidebar body worth drawing: when the window leaves less than this
/// beside the center pane's minimum, the sidebar folds to its rail until the window
/// grows again. The user's open/closed choice is untouched.
pub(crate) const MIN_SIDEBAR_BODY_PX: f32 = 200.;

/// Whether `window` is narrower than [`COMPACT_WINDOW_WIDTH_PX`].
pub fn is_compact_window(window: &Window) -> bool {
    design_viewport(window).width < COMPACT_WINDOW_WIDTH_PX
}

/// One arrow press on a focused dock handle.
pub(crate) const DOCK_KEYBOARD_STEP_PX: f32 = 16.;

/// Test hook: a dock's resize handle.
pub(crate) fn dock_resize_selector(position: DockPosition) -> &'static str {
    match position {
        DockPosition::Left => "dock-left-resize-handle",
        DockPosition::Bottom => "dock-bottom-resize-handle",
    }
}

/// The drag a dock handle starts, naming its dock.
#[derive(Debug)]
pub(crate) struct DockResizeDrag {
    dock: EntityId,
}

impl Dock {
    /// The size to draw at in a window of `viewport` (design px): the chosen size, shrunk
    /// so the center pane keeps its minimum, never below the dock's own minimum.
    pub(crate) fn rendered_size_px(&self, viewport: gpui::Size<f32>) -> f32 {
        let room = match self.position() {
            DockPosition::Left => viewport.width - RAIL_WIDTH_PX - MIN_CENTER_WIDTH_PX,
            DockPosition::Bottom => viewport.height - MIN_CENTER_HEIGHT_PX,
        };
        self.size_px().min(room).max(MIN_DOCK_SIZE_PX)
    }

    /// Whether a window of `viewport` (design px) is too narrow for this dock's body
    /// beside the center pane: only the left dock yields, folding to its rail.
    pub(crate) fn yields_to_center(&self, viewport: gpui::Size<f32>) -> bool {
        self.position() == DockPosition::Left
            && viewport.width - RAIL_WIDTH_PX - MIN_CENTER_WIDTH_PX < MIN_SIDEBAR_BODY_PX
    }

    /// The handle on the dock's inner edge: the right edge of the sidebar, the top edge
    /// of the console.
    pub(crate) fn resize_handle(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        let position = self.position();
        let selector = dock_resize_selector(position);
        let (cursor, label, tooltip) = match position {
            DockPosition::Left => (
                CursorStyle::ResizeLeftRight,
                "Resize the sidebar",
                "Drag to resize — or press Left and Right while this handle has focus",
            ),
            DockPosition::Bottom => (
                CursorStyle::ResizeUpDown,
                "Resize the console",
                "Drag to resize — or press Up and Down while this handle has focus",
            ),
        };
        div()
            .id(selector)
            .debug_selector(move || selector.to_owned())
            .track_focus(&self.resize_focus)
            // Laid over the dock's border, which is the visible line: the handle itself
            // only lights up on hover and keyboard focus.
            .absolute()
            .top_0()
            .map(|this| match position {
                DockPosition::Left => this.right_0().h_full().w(DynamicSpacing::Base04.rems(cx)),
                DockPosition::Bottom => this.left_0().w_full().h(DynamicSpacing::Base04.rems(cx)),
            })
            .cursor(cursor)
            .hover(|style| style.bg(colors.border_focused))
            .focus_visible(|style| style.bg(colors.border_focused))
            .role(Role::Splitter)
            .aria_label(SharedString::new_static(label))
            .tooltip(Tooltip::text(SharedString::new_static(tooltip)).builder())
            .on_drag(
                DockResizeDrag {
                    dock: cx.entity_id(),
                },
                |_, _, _, cx| cx.new(|_| Empty),
            )
            .on_key_down(cx.listener(Self::handle_resize_key))
            .into_any_element()
    }

    /// A drag of this dock's handle moved: the dock's edge follows the mouse. The
    /// listener sits on the dock body, so `bounds` is the dock's own box.
    pub(crate) fn handle_resize_drag(
        &mut self,
        event: &DragMoveEvent<DockResizeDrag>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).dock != cx.entity_id() {
            return;
        }
        let position = self.position();
        let cursor = match position {
            DockPosition::Left => CursorStyle::ResizeLeftRight,
            DockPosition::Bottom => CursorStyle::ResizeUpDown,
        };
        cx.set_active_drag_cursor_style(cursor, window);
        let window_px = match position {
            DockPosition::Left => event.event.position.x - event.bounds.origin.x,
            DockPosition::Bottom => event.bounds.bottom() - event.event.position.y,
        };
        let size = design_px(window_px, window);
        let viewport = design_viewport(window);
        let capped = match position {
            DockPosition::Left => size.min(viewport.width - RAIL_WIDTH_PX - MIN_CENTER_WIDTH_PX),
            DockPosition::Bottom => size.min(viewport.height - MIN_CENTER_HEIGHT_PX),
        };
        self.set_size_px(capped, cx);
    }

    fn handle_resize_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let grow = match (self.position(), event.keystroke.key.as_str()) {
            (DockPosition::Left, "right") | (DockPosition::Bottom, "up") => DOCK_KEYBOARD_STEP_PX,
            (DockPosition::Left, "left") | (DockPosition::Bottom, "down") => -DOCK_KEYBOARD_STEP_PX,
            _ => return,
        };
        // Step from what is drawn, so a dock the window shrank moves visibly at once.
        let drawn = self.rendered_size_px(design_viewport(window));
        self.set_size_px(drawn + grow, cx);
        cx.stop_propagation();
    }
}

/// A window length in design px (the unit [`Dock::size_px`] and [`px_to_rems`] use).
fn design_px(length: Pixels, window: &Window) -> f32 {
    let rem: f32 = window.rem_size().into();
    let length: f32 = length.into();
    if rem > 0. {
        length * ui::units::PIXELS_PER_REM / rem
    } else {
        length
    }
}

/// The window's size in design px.
pub(crate) fn design_viewport(window: &Window) -> gpui::Size<f32> {
    let viewport = window.viewport_size();
    gpui::Size {
        width: design_px(viewport.width, window),
        height: design_px(viewport.height, window),
    }
}

#[cfg(test)]
#[path = "dock_resize_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "dock_compact_tests.rs"]
mod compact_tests;
