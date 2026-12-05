//! A field without its own horizontal padding starts its text and placeholder at its
//! left edge (the picker query, board 24:677).

use gpui::{TestAppContext, px};
use ui::test_support::{draw_window, init_test};

use super::{PLACEHOLDER_SELECTOR, TEXT_INPUT_SELECTOR, TextInput};
use crate::init;

#[gpui::test]
fn test_an_unpadded_field_starts_its_placeholder_at_its_left_edge(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(|window, cx| {
        TextInput::new(window, cx)
            .with_placeholder("Type a command")
            .without_horizontal_padding()
    });
    draw_window(cx);

    let field = cx
        .debug_bounds(TEXT_INPUT_SELECTOR)
        .expect("the field draws");
    let label = cx
        .debug_bounds(PLACEHOLDER_SELECTOR)
        .expect("the empty field shows its placeholder");
    let text_line = cx
        .read(|cx| input.read_with(cx, |input, _| input.last_bounds.get()))
        .expect("the text line was laid out");
    assert_eq!(label.origin.x - field.origin.x, px(0.));
    assert_eq!(text_line.origin.x, field.origin.x);
}
