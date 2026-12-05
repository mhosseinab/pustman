//! The text area's placeholder and its optional focus ring (board 21:1499).

use gpui::{Focusable, TestAppContext};
use ui::test_support::{draw_window, init_test};

use super::TextArea;
use crate::input::PLACEHOLDER_SELECTOR;
use crate::{FOCUS_RING_SELECTOR, init};

#[gpui::test]
fn test_empty_text_area_shows_its_placeholder_until_text_arrives(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (area, cx) = cx.add_window_view(|window, cx| {
        TextArea::new(window, cx).with_placeholder("What these requests are for")
    });
    draw_window(cx);
    assert!(cx.debug_bounds(PLACEHOLDER_SELECTOR).is_some());

    area.update_in(cx, |area, _, cx| area.set_text("Payments", cx));
    draw_window(cx);
    assert!(cx.debug_bounds(PLACEHOLDER_SELECTOR).is_none());
}

#[gpui::test]
fn test_text_area_without_focus_ring_draws_none(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (area, cx) =
        cx.add_window_view(|window, cx| TextArea::new(window, cx).without_focus_ring());
    area.update_in(cx, |area, window, cx| {
        window.focus(&area.focus_handle(cx), cx);
    });
    draw_window(cx);
    assert!(cx.debug_bounds(FOCUS_RING_SELECTOR).is_none());
}
