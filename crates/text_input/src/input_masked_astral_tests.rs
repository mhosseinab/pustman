//! A masked field holding a character outside the Basic Multilingual Plane, driven
//! through the `EntityInputHandler` surface the platform's input methods use. The
//! platform counts one UTF-16 unit per mask, while the value's emoji is two, so every
//! range the platform sends must be mapped through the masks — never read as the
//! value's own UTF-16 offsets — and every range it reads back must count masks.

use gpui::{Entity, EntityInputHandler, Focusable, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::{MASK_CHARACTER, TextInput};
use crate::init;

/// Two characters around an astral one: three masks, four UTF-16 units of value.
const ASTRAL_VALUE: &str = "a\u{1F600}b";

fn masked_input<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<TextInput>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(|window, cx| {
        let mut input = TextInput::new(window, cx).with_masked();
        input.set_text(text, cx);
        input
    });
    let focus_handle = cx.read(|cx| input.read_with(cx, |input, cx| input.focus_handle(cx)));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);
    (input, cx)
}

fn masks(count: usize) -> String {
    MASK_CHARACTER.to_string().repeat(count)
}

fn value(input: &Entity<TextInput>, cx: &VisualTestContext) -> String {
    cx.read(|cx| input.read_with(cx, |input, _| input.text()))
}

#[gpui::test]
fn test_the_platform_reads_one_mask_for_an_astral_character(cx: &mut TestAppContext) {
    let (input, cx) = masked_input(cx, ASTRAL_VALUE);

    let (length, whole, middle, middle_actual) = cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            let length = input.text_length_utf16(window, cx);
            let whole = input.text_for_range(0..3, &mut None, window, cx);
            let mut actual = None;
            let middle = input.text_for_range(1..2, &mut actual, window, cx);
            (length, whole, middle, actual)
        })
    });

    assert_eq!(
        length,
        Some(3),
        "three masks, not the value's four UTF-16 units"
    );
    assert_eq!(whole.as_deref(), Some(masks(3).as_str()));
    assert_eq!(
        middle.as_deref(),
        Some(masks(1).as_str()),
        "the emoji reads as one mask"
    );
    assert_eq!(middle_actual, Some(1..2), "and spans one platform unit");
}

#[gpui::test]
fn test_a_platform_selection_over_the_astral_mask_selects_the_whole_character(
    cx: &mut TestAppContext,
) {
    let (input, cx) = masked_input(cx, ASTRAL_VALUE);

    let selection = cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.set_selected_text_range(1..2, window, cx);
            input.selected_text_range(false, window, cx)
        })
    });

    assert_eq!(
        selection.map(|selection| selection.range),
        Some(1..2),
        "the platform reads back the range it set, in masks"
    );
    let selected = cx.read(|cx| {
        input.read_with(cx, |input, _| {
            let range = input.selected_range();
            input.text().get(range).map(str::to_string)
        })
    });
    assert_eq!(
        selected.as_deref(),
        Some("\u{1F600}"),
        "the value's selection covers the whole emoji, never half of it"
    );
}

#[gpui::test]
fn test_an_astral_character_round_trips_through_platform_edits(cx: &mut TestAppContext) {
    let (input, cx) = masked_input(cx, ASTRAL_VALUE);

    // Replace the emoji's mask with a plain character.
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_text_in_range(Some(1..2), "X", window, cx)
        })
    });
    assert_eq!(
        value(&input, cx),
        "aXb",
        "the whole emoji went, nothing else"
    );

    // Insert an astral character at the end, in mask offsets.
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_text_in_range(Some(3..3), "\u{1F642}", window, cx)
        })
    });
    assert_eq!(value(&input, cx), "aXb\u{1F642}");

    // Compose one through the input method, then commit it.
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "\u{1F600}", Some(2..2), window, cx)
        })
    });
    let marked =
        cx.update(|window, cx| input.update(cx, |input, cx| input.marked_text_range(window, cx)));
    assert_eq!(
        marked,
        Some(4..5),
        "the composition is one mask wide, after the four before it"
    );
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_text_in_range(None, "\u{1F600}", window, cx)
        })
    });
    draw_window(cx);

    assert_eq!(
        value(&input, cx),
        "aXb\u{1F642}\u{1F600}",
        "the value keeps every character"
    );
    let (length, shown) = cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            (
                input.text_length_utf16(window, cx),
                input.text_for_range(0..5, &mut None, window, cx),
            )
        })
    });
    assert_eq!(length, Some(5), "one mask per character");
    assert_eq!(
        shown.as_deref(),
        Some(masks(5).as_str()),
        "the platform still reads only masks"
    );
}
