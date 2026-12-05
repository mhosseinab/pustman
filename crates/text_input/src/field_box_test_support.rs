//! The one check every bordered single-line field passes (fix-input-box): focused, it
//! shows exactly one focus indicator — the `ui::field_box` border, never the field's
//! own inset ring — and its text, caret and vertical centre sit where the box puts them.

use gpui::{Entity, Focusable, VisualTestContext, px};
use ui::prelude::*;
use ui::test_support::draw_window;

use crate::{FOCUS_RING_SELECTOR, TextInput};

/// Focus `input`, draw, and assert it sits in the field box painted under
/// `box_selector` as a single box: no inner ring, the text at the box's own inset
/// (1 px border + `Base08` padding), the caret at the text start, the text centred.
pub fn assert_single_boxed_field(
    cx: &mut VisualTestContext,
    input: &Entity<TextInput>,
    box_selector: &'static str,
) {
    cx.update(|window, cx| {
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    draw_window(cx);

    assert!(
        cx.read(|cx| !input.read(cx).draws_focus_ring()),
        "{box_selector}: the field is built `in_field_box()`, so it draws no ring of its own"
    );
    assert!(
        cx.debug_bounds(FOCUS_RING_SELECTOR).is_none(),
        "{box_selector}: no focus ring is painted inside the field's border"
    );
    let field_box = cx
        .debug_bounds(box_selector)
        .unwrap_or_else(|| panic!("{box_selector}: the field box paints"));
    let (text, caret) = cx.read(|cx| {
        let input = input.read(cx);
        (input.text_bounds(), input.caret_bounds())
    });
    let text = text.unwrap_or_else(|| panic!("{box_selector}: the text line was laid out"));
    let caret =
        caret.unwrap_or_else(|| panic!("{box_selector}: the focused field laid out its caret"));
    let inset = px(1.) + cx.update(|_, cx| DynamicSpacing::Base08.px(cx));
    assert_eq!(
        text.origin.x,
        field_box.origin.x + inset,
        "{box_selector}: the text starts at the box's own inset, not padded again"
    );
    assert_eq!(
        caret.origin.x, text.origin.x,
        "{box_selector}: the caret in the empty field sits at the text start"
    );
    let box_middle = field_box.origin.y + field_box.size.height / 2.;
    let text_middle = text.origin.y + text.size.height / 2.;
    assert!(
        (box_middle - text_middle).abs() <= px(1.),
        "{box_selector}: the text is centred in the box ({text_middle:?} vs {box_middle:?})"
    );
}
