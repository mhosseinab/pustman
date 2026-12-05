//! A text button can be a pressed toggle, like an icon button.

use gpui::{Context, IntoElement, ParentElement, Render, TestAppContext, Window};

use crate::components::button::Button;
use crate::h_flex;
use crate::test_support::{draw_window, init_test};

#[test]
fn test_button_toggle_state_reports_pressed() {
    assert_eq!(Button::new("docs", "Docs").toggled(), None);
    assert_eq!(
        Button::new("docs", "Docs").toggle_state(true).toggled(),
        Some(true)
    );
    assert_eq!(
        Button::new("docs", "Docs").toggle_state(false).toggled(),
        Some(false)
    );
}

struct Pressed;

impl Render for Pressed {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex().child(Button::new("docs", "Docs").toggle_state(true))
    }
}

#[gpui::test]
fn test_pressed_button_toggle_draws(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| Pressed);
    draw_window(cx);
    assert!(
        cx.debug_bounds(crate::components::button::BUTTON_CONTENT_SELECTOR)
            .is_some()
    );
}
