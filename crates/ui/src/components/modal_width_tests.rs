//! A dialog is 480 px wide whatever its content (board 21:7055).

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};

use super::Modal;
use crate::test_support::{draw_window, init_test};

struct Dialog;

impl Render for Dialog {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::h_flex().size(px(1000.)).items_start().child(
            div()
                .debug_selector(|| "dialog".to_owned())
                .child(Modal::new("Clear all history?").content("Short")),
        )
    }
}

#[gpui::test]
fn test_dialog_is_480_px_wide(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| Dialog);
    draw_window(cx);
    let dialog = cx.debug_bounds("dialog").expect("the dialog draws");
    assert_eq!(dialog.size.width, px(480.));
}
