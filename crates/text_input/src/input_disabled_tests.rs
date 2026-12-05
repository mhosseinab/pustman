//! A disabled field is out of reach: it takes no focus, so it never shows the focus ring
//! and never receives the editing keys.

use gpui::{Focusable, TestAppContext};
use ui::test_support::{draw_window, init_test};

use crate::{FOCUS_RING_SELECTOR, TextInput, init};

#[gpui::test]
fn test_a_disabled_text_input_takes_no_focus_and_draws_no_ring(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(TextInput::new);
    input.update(cx, |input, cx| input.set_disabled(true, cx));
    draw_window(cx);
    assert!(input.read_with(cx, |input, _| input.is_disabled()));

    let focus_handle = cx.read(|cx| input.read_with(cx, |input, cx| input.focus_handle(cx)));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);
    assert!(
        cx.debug_bounds(FOCUS_RING_SELECTOR).is_none(),
        "a disabled field never shows the ring"
    );

    input.update(cx, |input, cx| input.set_disabled(false, cx));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);
    assert!(
        cx.debug_bounds(FOCUS_RING_SELECTOR).is_some(),
        "turned back on, the field focuses as before"
    );
}
