//! Moving the caret to a byte offset never splits a character.

use gpui::{Focusable, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::TextArea;
use crate::init;

#[gpui::test]
fn test_move_caret_into_a_character_lands_on_its_start(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (area, cx): (_, &mut VisualTestContext) = cx.add_window_view(|window, cx| {
        let mut area = TextArea::new(window, cx);
        // "é" is two bytes: offset 2 falls inside it.
        area.set_text("aé b", cx);
        area
    });
    let focus_handle = cx.read(|cx| area.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);

    cx.update(|window, cx| area.update(cx, |area, cx| area.move_caret_to(2, window, cx)));
    assert_eq!(
        cx.read(|cx| area.read(cx).selected_range()),
        1..1,
        "an offset inside a character snaps back to the character's start"
    );

    cx.update(|window, cx| area.update(cx, |area, cx| area.move_caret_to(99, window, cx)));
    assert_eq!(
        cx.read(|cx| area.read(cx).selected_range()),
        5..5,
        "an offset past the end lands at the end"
    );

    // Typing at the snapped caret edits whole characters; a split one would panic.
    cx.update(|window, cx| area.update(cx, |area, cx| area.move_caret_to(2, window, cx)));
    cx.simulate_input("x");
    assert_eq!(cx.read(|cx| area.read(cx).text()), "axé b");
}
