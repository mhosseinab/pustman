//! The find bar's query field is one box (fix-input-box): focused, its border is the
//! only focus indicator and the text starts at the box's own inset.

use gpui::TestAppContext;
use text_input::field_box_test_support::assert_single_boxed_field;
use ui::test_support::init_test;

use super::{FIND_FIELD_SELECTOR, FindBar};

#[gpui::test]
fn test_focused_find_query_shows_one_box_with_text_at_its_inset(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (bar, cx) = cx.add_window_view(FindBar::new);
    let query = cx.read(|cx| bar.read(cx).query.clone());
    assert_single_boxed_field(cx, &query, FIND_FIELD_SELECTOR);
}
