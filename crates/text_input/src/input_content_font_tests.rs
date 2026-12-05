//! A field can draw its text as content (the URL, keys, values: the content font) or
//! small and muted (a description), per the request editor boards in Figma.

use gpui::{TestAppContext, font, px};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use super::TextInput;
use crate::init;

#[gpui::test]
fn test_a_content_font_field_shapes_its_text_in_the_content_font(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(|window, cx| {
        let mut input = TextInput::new(window, cx).with_content_font();
        input.set_text("{{base_url}}/orders", cx);
        input
    });
    draw_window(cx);

    let (shaped, chrome) = cx.update(|window, cx| {
        let shaped = input.read_with(cx, |input, _| {
            input
                .last_layout
                .borrow()
                .as_ref()
                .and_then(|line| line.runs.first().map(|run| run.font_id))
        });
        let mut chrome_probe = div().font_ui(cx);
        let chrome = window.text_system().resolve_font(&font(
            chrome_probe
                .style()
                .text
                .font_family
                .clone()
                .unwrap_or_default(),
        ));
        (shaped, chrome)
    });
    assert!(shaped.is_some(), "the field shaped its text");
    assert_ne!(
        shaped,
        Some(chrome),
        "a content field does not shape in the UI font"
    );
}

#[gpui::test]
fn test_a_small_field_shapes_its_text_at_the_small_size(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(|window, cx| {
        let mut input = TextInput::new(window, cx)
            .with_text_size(TextSize::Small)
            .with_text_color(Color::Muted);
        input.set_text("Filter by order status", cx);
        input
    });
    draw_window(cx);

    let font_size = cx.read(|cx| {
        input.read_with(cx, |input, _| {
            input
                .last_layout
                .borrow()
                .as_ref()
                .map(|line| line.font_size)
        })
    });
    assert_eq!(
        font_size,
        Some(px(12.)),
        "a description field draws at 12 px"
    );
}
