//! A focused field's box draws the focus colour (boards 25:2736, 26:418), and a trailing
//! control sits outside the box, 6 px after it (board 25:2938).

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};
use theme::ActiveTheme;

use super::{FormField, box_colors};
use crate::color::Color;
use crate::test_support::{draw_window, init_test};
use crate::v_flex;

struct Fields;

impl Render for Fields {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().w(px(454.)).child(
            FormField::new("location", "Location")
                .content(div().h(px(20.)))
                .trailing(
                    div()
                        .debug_selector(|| "browse".into())
                        .w(px(98.))
                        .h(px(28.)),
                ),
        )
    }
}

#[gpui::test]
fn test_a_trailing_control_sits_six_px_after_a_30_px_box(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| Fields);
    draw_window(cx);

    let field_box = cx
        .debug_bounds(Box::leak(
            FormField::box_selector("location").into_boxed_str(),
        ))
        .expect("the box draws");
    let browse = cx
        .debug_bounds("browse")
        .expect("the trailing control draws");
    assert_eq!(field_box.size.height, px(30.));
    assert_eq!(field_box.size.width, px(350.));
    assert_eq!(browse.origin.x - field_box.right(), px(6.));
}

#[gpui::test]
fn test_focus_colours_the_border_but_an_error_wins(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        let colors = *cx.theme().colors();
        assert_eq!(box_colors(false, false, true, cx).1, colors.border_focused);
        assert_eq!(box_colors(false, false, false, cx).1, colors.border);
        assert_eq!(box_colors(false, true, true, cx).1, Color::Error.color(cx));
        assert_eq!(box_colors(true, false, true, cx).1, colors.border_disabled);
    });
}
