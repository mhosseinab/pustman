//! The keyboard's Copy and Cut on a masked field: while the field shows masks, the
//! value must not reach the clipboard, and Cut must not delete what it cannot copy.

use gpui::{ClipboardItem, Context, Entity, Focusable, TestAppContext, VisualTestContext, Window};
use ui::test_support::{draw_window, init_test};

use super::TextInput;
use crate::init;

/// An obviously fake fixture secret, so secret scanners and reviewers do not trip on it.
const FAKE_SECRET: &str = "hunter2-REDACTED-example";
const CLIPBOARD_BEFORE: &str = "clipboard-before";

fn open_input<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    build: impl FnOnce(&mut Window, &mut Context<TextInput>) -> TextInput,
) -> (Entity<TextInput>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(|window, cx| {
        let mut input = build(window, cx);
        input.set_text(text, cx);
        input
    });
    let focus_handle = cx.read(|cx| input.read_with(cx, |input, cx| input.focus_handle(cx)));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);
    cx.write_to_clipboard(ClipboardItem::new_string(String::from(CLIPBOARD_BEFORE)));
    (input, cx)
}

fn keys(action: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-a {modifier}-{action}")
}

fn clipboard_text(cx: &mut VisualTestContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui::test]
fn test_copy_shortcut_in_a_masked_field_leaves_the_clipboard_untouched(cx: &mut TestAppContext) {
    let (_input, cx) = open_input(cx, FAKE_SECRET, |window, cx| {
        TextInput::new(window, cx).with_masked()
    });
    cx.simulate_keystrokes(&keys("c"));
    cx.run_until_parked();
    assert_eq!(clipboard_text(cx), Some(String::from(CLIPBOARD_BEFORE)));
}

#[gpui::test]
fn test_cut_shortcut_in_a_masked_field_neither_copies_nor_deletes(cx: &mut TestAppContext) {
    let (input, cx) = open_input(cx, FAKE_SECRET, |window, cx| {
        TextInput::new(window, cx).with_masked()
    });
    cx.simulate_keystrokes(&keys("x"));
    cx.run_until_parked();
    assert_eq!(clipboard_text(cx), Some(String::from(CLIPBOARD_BEFORE)));
    assert_eq!(cx.read(|cx| input.read(cx).text()), FAKE_SECRET);
}

#[gpui::test]
fn test_copy_shortcut_in_a_masked_field_showing_its_exception_copies_the_text(
    cx: &mut TestAppContext,
) {
    let reference = "{{token}}";
    let (_input, cx) = open_input(cx, reference, |window, cx| {
        TextInput::new(window, cx)
            .with_masked()
            .with_unmasked_when(|text| text.starts_with("{{"))
    });
    cx.simulate_keystrokes(&keys("c"));
    cx.run_until_parked();
    assert_eq!(clipboard_text(cx), Some(String::from(reference)));
}

#[gpui::test]
fn test_copy_shortcut_in_an_unmasked_field_copies_the_selection(cx: &mut TestAppContext) {
    let (_input, cx) = open_input(cx, "plain value", TextInput::new);
    cx.simulate_keystrokes(&keys("c"));
    cx.run_until_parked();
    assert_eq!(clipboard_text(cx), Some(String::from("plain value")));
}
