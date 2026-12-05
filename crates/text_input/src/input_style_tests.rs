//! The field's paint options for host-drawn boxes (Figma pixel pass): text colour, a
//! one-line placeholder, the optional focus ring and the disabled colour.

use gpui::{Focusable, TestAppContext, VisualTestContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use super::{PLACEHOLDER_SELECTOR, TextInput};
use crate::{FOCUS_RING_SELECTOR, init};

fn input(
    cx: &mut TestAppContext,
    build: impl FnOnce(TextInput) -> TextInput + 'static,
) -> (gpui::Entity<TextInput>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(|window, cx| build(TextInput::new(window, cx)));
    draw_window(cx);
    (input, cx)
}

#[gpui::test]
fn test_text_paints_in_the_colour_the_host_asked_for(cx: &mut TestAppContext) {
    let (input, cx) = input(cx, |input| input.with_text_color(Color::Muted));
    input.update_in(cx, |input, _, cx| input.set_text("orders", cx));
    draw_window(cx);
    let colour = cx.read(|cx| input.read(cx).current_text_color());
    assert_eq!(
        colour,
        Color::Muted,
        "the line shapes in the field's colour"
    );
}

#[gpui::test]
fn test_disabled_field_uses_its_disabled_text_colour(cx: &mut TestAppContext) {
    let (input, cx) = input(cx, |input| input.with_disabled_text_color(Color::Muted));
    input.update_in(cx, |input, _, cx| input.set_disabled(true, cx));
    let colour = cx.read(|cx| input.read(cx).current_text_color());
    assert_eq!(colour, Color::Muted);
}

#[gpui::test]
fn test_field_without_focus_ring_draws_none_when_focused(cx: &mut TestAppContext) {
    let (input, cx) = input(cx, |input| input.without_focus_ring());
    input.update_in(cx, |input, window, cx| {
        window.focus(&input.focus_handle(cx), cx);
    });
    draw_window(cx);
    assert!(
        cx.debug_bounds(FOCUS_RING_SELECTOR).is_none(),
        "the host draws the focused box; the field adds no ring of its own"
    );
}

#[gpui::test]
fn test_long_placeholder_stays_on_one_line(cx: &mut TestAppContext) {
    let (_input, cx) = input(cx, |input| {
        input.with_placeholder(
            "A very long placeholder that is far wider than the field it sits in, \
             long enough that it would wrap many times over if it were allowed to",
        )
    });
    let label = cx
        .debug_bounds(PLACEHOLDER_SELECTOR)
        .expect("the empty field shows its placeholder");
    let line_height = cx.update(|window, _| window.line_height());
    assert!(
        label.size.height <= line_height,
        "the placeholder is one line high ({:?} > {:?})",
        label.size.height,
        line_height
    );
}
