//! Where the overlay puts a modal: a dialog splits the free height 5 : 7 above and below
//! it (board 21:7055), a top-anchored picker sits at its offset (board 23:4205).

use gpui::{
    App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, Render, Styled, TestAppContext, Window, div, px, size,
};
use ui::test_support::{draw_window, init_test};

use crate::modal_layer::{MODAL_CONTAINER_ID, MODAL_LAYER_ID};
use crate::{ModalPlacement, ModalView, Workspace, init};

struct Sized {
    focus_handle: FocusHandle,
    placement: ModalPlacement,
}

impl Render for Sized {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus_handle)
            .w(px(480.))
            .h(px(110.))
    }
}

impl Focusable for Sized {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for Sized {}

impl ModalView for Sized {
    fn placement(&self) -> ModalPlacement {
        self.placement
    }
}

fn modal_top(cx: &mut TestAppContext, placement: ModalPlacement) -> (f32, f32) {
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, |_, cx| Sized {
                focus_handle: cx.focus_handle(),
                placement,
            });
        });
    });
    draw_window(cx);
    let layer = cx.debug_bounds(MODAL_LAYER_ID).expect("the overlay draws");
    let modal = cx
        .debug_bounds(MODAL_CONTAINER_ID)
        .expect("the modal draws");
    (
        f32::from(modal.top() - layer.top()),
        f32::from(layer.size.height),
    )
}

#[gpui::test]
fn test_dialog_sits_five_twelfths_down_the_free_height(cx: &mut TestAppContext) {
    let (top, height) = modal_top(cx, ModalPlacement::Dialog);
    let expected = (height - 110.) * 5. / 12.;
    assert!(
        (top - expected).abs() <= 1.,
        "dialog top {top} should be about {expected}"
    );
}

#[gpui::test]
fn test_top_placed_modal_sits_at_its_offset(cx: &mut TestAppContext) {
    let (top, _) = modal_top(cx, ModalPlacement::Top(56.));
    assert_eq!(top, 56.);
}
