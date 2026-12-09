//! A press on the drag area whose release lands outside the window reaches no handler,
//! so the move it armed is still armed; a later hover with no button held must not start
//! a window move. The test platform panics in `start_window_move`, so getting through
//! the hover proves no move started.

use gpui::{
    Decorations, Modifiers, MouseButton, TestAppContext, Tiling, VisualTestContext, point, px,
};
use ui::test_support::{draw_window, init_test};

use crate::title_bar::TITLE_BAR_SELECTOR;
use crate::{Workspace, init};

fn client_decorated_window(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(init_test);
    cx.update(init);
    let (_workspace, cx) = cx.add_window_view(Workspace::new);
    let window = cx.windows()[0];
    cx.simulate_window_decorations_change(
        window,
        Decorations::Client {
            tiling: Tiling::default(),
        },
    );
    draw_window(cx);
    cx
}

#[gpui::test]
fn a_hover_without_a_held_button_after_a_release_outside_the_window_does_not_move_it(
    cx: &mut TestAppContext,
) {
    let cx = client_decorated_window(cx);
    let title_bar = cx
        .debug_bounds(TITLE_BAR_SELECTOR)
        .expect("a client-decorated window draws its own title bar");
    let drag_area = point(title_bar.origin.x + px(200.), title_bar.center().y);

    cx.simulate_mouse_down(drag_area, MouseButton::Left, Modifiers::none());
    // The release happened outside the window: no mouse-up event arrives.
    cx.simulate_mouse_move(drag_area, None::<MouseButton>, Modifiers::none());
    cx.run_until_parked();

    assert!(
        cx.debug_bounds(TITLE_BAR_SELECTOR).is_some(),
        "the title bar still draws after the hover"
    );
}
