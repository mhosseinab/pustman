//! Only the selected segment carries an outline, so an inactive chip is its label plus
//! 8 px a side (board 24:4097's 189 px track), and a `ButtonSize::None` button has no
//! side padding (board 24:4764) beyond its 1 px border.

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, TestAppContext, Window, div,
    px,
};

use crate::components::button::{BUTTON_CONTENT_SELECTOR, Button, ButtonSize};
use crate::components::tab::Tab;
use crate::components::tab_bar::TabBar;
use crate::h_flex;
use crate::test_support::{draw_window, init_test};

fn segment_width(cx: &mut TestAppContext, selected_first: bool) -> gpui::Pixels {
    cx.update(init_test);
    let (_bar, cx) = cx.add_window_view(|_, cx| {
        let tabs = if selected_first {
            vec![Tab::new("all", "All"), Tab::new("info", "Info")]
        } else {
            vec![Tab::new("info", "Info"), Tab::new("all", "All")]
        };
        TabBar::new(cx).segmented().with_tabs(tabs)
    });
    draw_window(cx);
    cx.debug_bounds("all").expect("segment draws").size.width
}

#[gpui::test]
fn test_an_inactive_segment_is_two_px_narrower_than_the_selected_one(cx: &mut TestAppContext) {
    let selected = segment_width(cx, true);
    let inactive = segment_width(cx, false);
    assert_eq!(selected - inactive, px(2.));
}

struct Bare;

impl Render for Bare {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex().child(
            div()
                .debug_selector(|| "bare".to_owned())
                .child(Button::new("headers", "Request headers").size(ButtonSize::None)),
        )
    }
}

#[gpui::test]
fn test_a_size_none_button_has_no_side_padding(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| Bare);
    draw_window(cx);
    let outer = cx.debug_bounds("bare").expect("the button draws");
    let content = cx
        .debug_bounds(BUTTON_CONTENT_SELECTOR)
        .expect("the content draws");
    // Only the button's 1 px border is left between its edge and its content.
    assert_eq!(content.left() - outer.left(), px(1.));
    assert_eq!(outer.right() - content.right(), px(1.));
}
