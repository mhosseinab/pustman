//! The modal layer: one dialog at a time, over everything else (PRD §3).
//!
//! A dialog opts in with [`ModalView`]; [`ModalLayer`] hosts exactly one of them, holds
//! keyboard focus while it is open and hands focus back when it goes — on Escape, on a
//! click outside the dialog, or on the dialog's own [`gpui::DismissEvent`]. Zed's GPL
//! `workspace` crate has a modal layer of its own; this is our shape of the same idea.

use std::any::TypeId;

use gpui::{
    AnyElement, AnyView, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseDownEvent, Render, Subscription, Window, div, px,
};
use ui::prelude::*;

use crate::Workspace;

/// Where a dialog sits vertically: the free height above it and below it split 5 : 7,
/// so a dialog rides a little above centre. Fitted to every `Modal/…` frame in the
/// Figma file (21:7055 puts a 110 px dialog at y=288, 21:1108 a 126 px one at 281):
/// top = (800 − height) × 5/12 within a pixel or two.
const MODAL_SPACE_ABOVE: f32 = 5.;
const MODAL_SPACE_BELOW: f32 = 7.;

/// Where a [`ModalView`] is placed on the overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ModalPlacement {
    /// Horizontally centred, a little above the vertical centre (dialogs).
    #[default]
    Dialog,
    /// Horizontally centred, its top this many pixels below the window's top — a
    /// picker that drops from the title bar (board 23:4205: y=56/57).
    Top(f32),
}

/// The overlay's element id and test selector: one singleton region of the shell.
const MODAL_LAYER_ID: &str = "modal-layer";

/// The element id of the box the open modal view sits in — what a click "outside the
/// modal" is measured against, and what tests find the dialog by.
const MODAL_CONTAINER_ID: &str = "modal-container";

/// How many tab stops [`ModalLayer::move_focus`] walks looking for one inside the modal.
const MAX_TAB_STOP_HOPS: usize = 512;

/// A view the [`ModalLayer`] can host: renders, takes keyboard focus and says when it is
/// done by emitting [`DismissEvent`]. Implementers opt in with `impl ModalView for … {}`.
pub trait ModalView: Render + Focusable + EventEmitter<DismissEvent> {
    /// Where the overlay places this view; dialogs keep the default.
    fn placement(&self) -> ModalPlacement {
        ModalPlacement::Dialog
    }
}

/// The modal on screen, with everything needed to take it down again.
pub struct ActiveModal {
    /// The modal view, type-erased so the layer can host any of them.
    view: AnyView,
    /// Which modal type this is — [`ModalLayer::toggle_modal`] closes a modal when asked
    /// to open a second one of the same type.
    type_id: TypeId,
    /// Where the overlay places it.
    placement: ModalPlacement,
    /// Where keyboard focus goes while the modal is open.
    focus_handle: FocusHandle,
    /// Where keyboard focus goes back to when the modal closes.
    previous_focus: Option<FocusHandle>,
    /// Held so the [`DismissEvent`] subscription keeps firing; dropping it when the modal
    /// goes is what detaches the dialog.
    _subscription: Subscription,
}

/// The modal layer: at most one modal at a time.
#[derive(Default)]
pub struct ModalLayer {
    active: Option<ActiveModal>,
}

impl ModalLayer {
    /// Open the modal `build` makes — or close it if a modal of that type is already
    /// open. Any other open modal goes first: one at a time.
    pub fn toggle_modal<V: ModalView>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Workspace>,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.type_id == TypeId::of::<V>())
        {
            self.dismiss(window, cx);
            return;
        }

        // One at a time: whatever was open gives focus back before the new modal takes it.
        self.dismiss(window, cx);

        let previous_focus = window.focused(cx);
        let view = cx.new(|cx| build(window, cx));
        let subscription = cx.subscribe_in::<V, DismissEvent>(
            &view,
            window,
            |workspace, _view, _event, window, cx| {
                workspace.modal_layer.dismiss(window, cx);
            },
        );
        let active = ActiveModal {
            type_id: TypeId::of::<V>(),
            placement: view.read(cx).placement(),
            focus_handle: view.read(cx).focus_handle(cx),
            view: view.into(),
            previous_focus,
            _subscription: subscription,
        };
        window.focus(&active.focus_handle, cx);
        self.active = Some(active);
        cx.notify();
    }

    /// Take the open modal down, if any, and give keyboard focus back where it came from.
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Workspace>) {
        let Some(active) = self.active.take() else {
            return;
        };
        if let Some(previous_focus) = active.previous_focus {
            window.focus(&previous_focus, cx);
        }
        // `active` drops at the end of this method: that detaches the DismissEvent
        // subscription and lets the modal view go.
        cx.notify();
    }

    /// Move focus to the next (or previous) tab stop. While a modal holds focus the walk
    /// skips every stop outside it, so Tab cycles inside the modal instead of reaching
    /// what the scrim covers; GPUI's own walk spans the whole window.
    pub fn move_focus(&self, forward: bool, window: &mut Window, cx: &mut App) {
        let step = |window: &mut Window, cx: &mut App| {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
        };
        let Some(modal) = self
            .active
            .as_ref()
            .map(|active| active.focus_handle.clone())
            .filter(|handle| handle.contains_focused(window, cx))
        else {
            step(window, cx);
            return;
        };
        let start = window.focused(cx);
        // Bounded: a modal with no tab stops of its own must not spin forever.
        for _ in 0..MAX_TAB_STOP_HOPS {
            step(window, cx);
            let now = window.focused(cx);
            if modal.contains_focused(window, cx) || now == start {
                return;
            }
        }
        if let Some(start) = start {
            window.focus(&start, cx);
        }
    }

    /// Whether a modal is on screen.
    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    /// The open modal, if it is a `V`.
    pub fn active_modal<V: ModalView>(&self) -> Option<Entity<V>> {
        let active = self.active.as_ref()?;
        if active.type_id != TypeId::of::<V>() {
            return None;
        }
        active.view.clone().downcast::<V>().ok()
    }
}

impl Workspace {
    /// Show the modal `build` makes, or close it if one of that type is open
    /// ([`ModalLayer::toggle_modal`]).
    pub fn toggle_modal<V: ModalView>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) {
        self.modal_layer.toggle_modal(window, cx, build);
    }

    /// Close the open modal, if any ([`ModalLayer::dismiss`]).
    pub fn dismiss_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_layer.dismiss(window, cx);
    }

    /// The modal layer — how tests and later changes read its state.
    pub fn modal_layer(&self) -> &ModalLayer {
        &self.modal_layer
    }

    /// The modal layer's overlay: while a modal is open, a full-size layer above
    /// everything that occludes what is behind it and hosts the modal centered. Escape
    /// or a click outside the modal dismisses it. `workspace.rs` appends it last, so it
    /// draws over the toasts too.
    pub(crate) fn modal_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(active) = self.modal_layer.active.as_ref() else {
            return div().into_any_element();
        };
        let modal_view = active.view.clone();
        let placement = active.placement;

        div()
            .id(MODAL_LAYER_ID)
            .debug_selector(|| MODAL_LAYER_ID.to_owned())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            // Every modal dims the window behind it (user decision, board 26:7611).
            .bg(cx.theme().colors().scrim_background)
            .flex()
            .flex_col()
            .items_center()
            // Escape closes the modal. There is no dismiss action to answer it with yet
            // (pustman_actions has none and none is added here), so the layer
            // takes the key itself until a later change moves it to an action.
            .on_key_down(cx.listener(|workspace, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    workspace.dismiss_modal(window, cx);
                    cx.stop_propagation();
                }
            }))
            .map(|this| match placement {
                ModalPlacement::Dialog => this.child(spacer(MODAL_SPACE_ABOVE)),
                ModalPlacement::Top(offset) => this.child(div().flex_none().h(px(offset))),
            })
            .child(
                div()
                    .id(MODAL_CONTAINER_ID)
                    .flex_none()
                    .debug_selector(|| MODAL_CONTAINER_ID.to_owned())
                    .max_w_full()
                    .max_h_full()
                    .on_mouse_down_out(cx.listener(
                        |workspace, _event: &MouseDownEvent, window, cx| {
                            workspace.dismiss_modal(window, cx);
                        },
                    ))
                    .child(modal_view),
            )
            .child(spacer(match placement {
                ModalPlacement::Dialog => MODAL_SPACE_BELOW,
                ModalPlacement::Top(_) => 1.,
            }))
            .into_any_element()
    }
}

/// A flexible gap taking `share` parts of the overlay's free height.
fn spacer(share: f32) -> gpui::Div {
    let mut spacer = div().flex_basis(px(0.)).min_h_0();
    spacer.style().flex_grow = Some(share);
    spacer
}

#[cfg(test)]
#[path = "modal_layer_placement_tests.rs"]
mod placement_tests;

#[cfg(test)]
#[path = "modal_layer_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "modal_layer_tab_tests.rs"]
mod tab_tests;
