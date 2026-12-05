//! A toast is 380 px wide however short its message (Figma `Toast`, 10:898).

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};

use crate::components::toast::Toast;
use crate::h_flex;
use crate::test_support::{draw_window, init_test};

struct OneToast;

impl Render for OneToast {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex().w(px(1000.)).items_start().child(
            div()
                .debug_selector(|| "toast".to_owned())
                .child(Toast::new("saved", "Saved")),
        )
    }
}

#[gpui::test]
fn test_toast_is_380_px_wide_even_with_a_short_message(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| OneToast);
    draw_window(cx);
    let toast = cx.debug_bounds("toast").expect("the toast draws");
    assert_eq!(toast.size.width, px(380.));
}
