//! The placeholder of a line-numbered area starts past the gutter, not under "1".

use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};

use super::TextArea;
use crate::init;
use crate::input::PLACEHOLDER_SELECTOR;

fn placeholder_left(line_numbers: bool, cx: &mut TestAppContext) -> gpui::Pixels {
    let (_area, cx) = cx.add_window_view(|window, cx| {
        TextArea::new(window, cx)
            .with_line_numbers(line_numbers)
            .with_placeholder("Write a query")
    });
    draw_window(cx);
    draw_window(cx);
    cx.debug_bounds(PLACEHOLDER_SELECTOR)
        .map(|bounds| bounds.left())
        .unwrap_or_default()
}

#[gpui::test]
fn test_placeholder_does_not_overlap_the_line_number_gutter(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let plain = placeholder_left(false, cx);
    let numbered = placeholder_left(true, cx);
    assert!(
        numbered > plain,
        "numbered placeholder at {numbered:?} must sit right of the gutter (plain at {plain:?})"
    );
}
