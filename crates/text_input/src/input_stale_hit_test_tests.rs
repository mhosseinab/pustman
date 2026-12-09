//! A click that lands in the same frame as an edit must not read the previous text's
//! geometry: that layout's offsets can lie past the new text or inside a multi-byte
//! character.

use gpui::{TestAppContext, point, px};
use ui::test_support::{draw_window, init_test};

use super::TextInput;
use crate::init;

#[gpui::test]
fn a_click_before_the_edited_text_is_laid_out_stays_inside_the_new_text(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(TextInput::new);
    input.update(cx, |input, cx| {
        input.set_text("https://api.example.com/orders", cx)
    });
    draw_window(cx);
    let near_the_end = cx.read(|cx| {
        let bounds = input.read(cx).text_bounds().expect("the field was drawn");
        point(
            bounds.right() - px(2.),
            bounds.top() + bounds.size.height / 2.,
        )
    });

    // Shorter text with a multi-byte character, not yet painted.
    input.update(cx, |input, cx| input.set_text("é", cx));
    let offset = cx.read(|cx| input.read(cx).index_for_mouse_position(near_the_end));

    let text_len = "é".len();
    assert!(offset <= text_len, "offset {offset} is past the text");
    assert!(
        "é".is_char_boundary(offset),
        "offset {offset} splits a character"
    );
}

#[gpui::test]
fn a_click_after_the_edited_text_is_laid_out_uses_the_new_geometry(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(TextInput::new);
    input.update(cx, |input, cx| input.set_text("orders", cx));
    draw_window(cx);
    let past_the_end = cx.read(|cx| {
        let bounds = input.read(cx).text_bounds().expect("the field was drawn");
        point(
            bounds.right() + px(100.),
            bounds.top() + bounds.size.height / 2.,
        )
    });

    assert_eq!(
        cx.read(|cx| input.read(cx).index_for_mouse_position(past_the_end)),
        "orders".len()
    );
}
