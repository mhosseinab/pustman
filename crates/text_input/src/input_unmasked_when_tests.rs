//! Masked mode's one exception: a masked field built with
//! [`TextInput::with_unmasked_when`] shows its text in clear exactly while the caller's
//! rule says the whole text holds no secret — to the painted line and to the platform
//! alike — and masks again as soon as it does not.

use gpui::{EntityInputHandler, Focusable, TestAppContext};
use ui::test_support::{draw_window, init_test};

use super::{MASK_CHARACTER, TextInput};
use crate::init;

/// A stand-in rule: the text is exactly `{{ref}}`.
fn is_reference(text: &str) -> bool {
    text == "{{ref}}"
}

#[gpui::test]
fn test_a_masked_field_shows_text_its_rule_names_in_clear_and_masks_anything_else(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(|window, cx| {
        let mut input = TextInput::new(window, cx)
            .with_masked()
            .with_unmasked_when(is_reference);
        input.set_text("{{ref}}", cx);
        input
    });
    let focus_handle = cx.read(|cx| input.read_with(cx, |input, cx| input.focus_handle(cx)));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);

    cx.read(|cx| {
        input.read_with(cx, |input, _| {
            assert!(input.is_masked(), "the field is still a masked field");
            assert!(!input.masks_now());
            assert_eq!(input.display_text(), "{{ref}}");
        })
    });
    let platform = cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.text_for_range(0..7, &mut None, window, cx)
        })
    });
    assert_eq!(platform.as_deref(), Some("{{ref}}"));

    cx.update(|_, cx| {
        input.update(cx, |input, cx| input.set_text("abc{{ref}}", cx));
    });
    draw_window(cx);
    let masks: String = std::iter::repeat_n(MASK_CHARACTER, 10).collect();
    cx.read(|cx| {
        input.read_with(cx, |input, _| {
            assert!(input.masks_now());
            assert_eq!(input.display_text(), masks);
        })
    });
}
