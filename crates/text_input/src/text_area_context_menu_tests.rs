//! The multi-line area opens the same right-click menu as the single-line field, and
//! its Undo follows the area's own history.

use gpui::{Focusable, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::TextArea;
use crate::field_menu::UNDO_ENTRY;
use crate::init;

#[gpui::test]
fn test_right_click_in_a_text_area_opens_the_menu_with_undo_after_an_edit(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (area, cx) = cx.add_window_view(TextArea::new);
    let cx: &mut VisualTestContext = cx;
    let focus = cx.read(|cx| area.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
    cx.simulate_input("line one");
    draw_window(cx);

    let Some(bounds) = cx.read(|cx| area.read(cx).last_bounds.get()) else {
        panic!("the area was painted");
    };
    cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(bounds.center(), MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    let undo = cx.read(|cx| {
        let Some(menu) = area.read(cx).context_menu() else {
            panic!("the menu is open");
        };
        menu.read(cx)
            .entries()
            .into_iter()
            .find(|(label, _)| label.as_ref() == UNDO_ENTRY)
    });
    assert_eq!(undo.map(|(_, enabled)| enabled), Some(true));
}
