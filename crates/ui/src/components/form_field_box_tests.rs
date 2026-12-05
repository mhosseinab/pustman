//! A dialog field's box is 34 px tall (board 21:1499), and a caption-less field draws
//! no caption at all.

use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, px};

use super::FormField;
use crate::test_support::{draw_window, init_test};
use crate::v_flex;

struct Fields;

impl Render for Fields {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(400.))
            .child(FormField::new("name", "Name").content(div().h(px(20.))))
            .child(
                FormField::new("search", "Search")
                    .without_caption()
                    .content(div().h(px(20.))),
            )
    }
}

#[gpui::test]
fn test_form_field_box_is_34_px_and_caption_can_be_left_out(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| Fields);
    draw_window(cx);

    let name_box = cx
        .debug_bounds(Box::leak(FormField::box_selector("name").into_boxed_str()))
        .expect("the box draws");
    assert_eq!(name_box.size.height, px(34.));
    assert!(
        cx.debug_bounds(Box::leak(
            FormField::label_selector("name").into_boxed_str()
        ))
        .is_some()
    );
    assert!(
        cx.debug_bounds(Box::leak(
            FormField::label_selector("search").into_boxed_str()
        ))
        .is_none(),
        "a caption-less field draws no caption"
    );
}
