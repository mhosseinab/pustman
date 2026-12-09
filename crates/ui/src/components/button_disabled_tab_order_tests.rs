//! A disabled button with a tab index stays out of the tab order.

use gpui::{Context, FocusHandle, IntoElement, Render, TestAppContext, Window};

use super::Button;
use crate::prelude::*;
use crate::test_support::{draw_window, init_test};

struct ThreeButtons {
    first: FocusHandle,
    last: FocusHandle,
}

impl Render for ThreeButtons {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(
                Button::new("first", "First")
                    .focus_handle(self.first.clone())
                    .tab_index(0)
                    .on_click(|_, _, _| {}),
            )
            .child(
                Button::new("disabled", "Disabled")
                    .tab_index(1)
                    .disabled(true)
                    .on_click(|_, _, _| {}),
            )
            .child(
                Button::new("last", "Last")
                    .focus_handle(self.last.clone())
                    .tab_index(2)
                    .on_click(|_, _, _| {}),
            )
    }
}

#[gpui::test]
fn test_tab_skips_a_disabled_button_that_has_a_tab_index(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (view, cx) = cx.add_window_view(|_, cx| ThreeButtons {
        first: cx.focus_handle(),
        last: cx.focus_handle(),
    });
    draw_window(cx);
    let (first, last) = cx.read(|cx| {
        let view = view.read(cx);
        (view.first.clone(), view.last.clone())
    });
    cx.update(|window, cx| window.focus(&first, cx));
    draw_window(cx);

    cx.update(|window, cx| window.focus_next(cx));
    draw_window(cx);

    assert!(
        cx.update(|window, _| last.is_focused(window)),
        "Tab went from the first button straight to the last one"
    );
}
