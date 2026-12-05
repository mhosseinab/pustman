//! Button options the Figma pass added: a start-aligned full-width button, and the
//! faded-accent look of a disabled Filled button (the default stays the neutral fill).

use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, px};

use crate::components::behavior::{Disableable, FixedWidth};
use crate::components::button::{BUTTON_CONTENT_SELECTOR, Button, ButtonStyle};
use crate::h_flex;
use crate::test_support::{draw_window, init_test};

struct FullWidth {
    align_start: bool,
}

impl Render for FullWidth {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let button = Button::new("method", "GET").content_font().full_width();
        h_flex().w(px(400.)).child(if self.align_start {
            button.align_start()
        } else {
            button
        })
    }
}

fn content_left(cx: &mut TestAppContext, align_start: bool) -> gpui::Pixels {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| FullWidth { align_start });
    draw_window(cx);
    cx.debug_bounds(BUTTON_CONTENT_SELECTOR)
        .expect("the button paints its content")
        .left()
}

#[gpui::test]
fn test_full_width_button_aligned_start_keeps_content_at_the_left_edge(cx: &mut TestAppContext) {
    let left = content_left(cx, true);
    assert!(
        left < px(20.),
        "content starts at the padding, got {left:?}"
    );
}

#[gpui::test]
fn test_full_width_button_centres_content_by_default(cx: &mut TestAppContext) {
    let left = content_left(cx, false);
    assert!(left > px(100.), "content is centred, got {left:?}");
}

struct DisabledFilled;

impl Render for DisabledFilled {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex().child(
            Button::new("send", "Send")
                .style(ButtonStyle::Filled)
                .fade_when_disabled()
                .disabled(true),
        )
    }
}

#[gpui::test]
fn test_faded_disabled_filled_button_still_renders(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| DisabledFilled);
    draw_window(cx);
    assert!(cx.debug_bounds(BUTTON_CONTENT_SELECTOR).is_some());
}
