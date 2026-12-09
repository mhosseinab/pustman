//! A text field tells assistive technology what it is for and what it holds: the host's
//! label (or the placeholder when there is none) and the value as painted — masks, never
//! the secret, in masked mode.

use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::test_support::init_test;

use super::{TextInput, TextInputA11y};
use crate::init;

fn field(
    cx: &mut TestAppContext,
    build: impl FnOnce(TextInput) -> TextInput + 'static,
) -> (Entity<TextInput>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    cx.add_window_view(|window, cx| build(TextInput::new(window, cx)))
}

fn info(cx: &mut VisualTestContext, input: &Entity<TextInput>) -> TextInputA11y {
    cx.read(|cx| input.read(cx).accessible_info())
}

#[gpui::test]
fn a_field_is_announced_by_the_label_its_host_gives_it(cx: &mut TestAppContext) {
    let (input, cx) = field(cx, |input| {
        input
            .with_placeholder("https://api.example.com")
            .with_accessible_label("Request URL")
    });

    let info = info(cx, &input);
    assert_eq!(info.label.as_deref(), Some("Request URL"));
    assert_eq!(info.placeholder.as_deref(), Some("https://api.example.com"));
}

#[gpui::test]
fn a_field_without_a_label_is_announced_by_its_placeholder(cx: &mut TestAppContext) {
    let (input, cx) = field(cx, |input| input.with_placeholder("Type a command"));

    assert_eq!(info(cx, &input).label.as_deref(), Some("Type a command"));
}

#[gpui::test]
fn a_field_exposes_its_typed_value(cx: &mut TestAppContext) {
    let (input, cx) = field(cx, |input| input);
    input.update(cx, |input, cx| input.set_text("orders", cx));

    assert_eq!(info(cx, &input).value, "orders");
}

#[gpui::test]
fn a_masked_field_exposes_masks_and_never_the_secret(cx: &mut TestAppContext) {
    let (input, cx) = field(cx, |input| input.with_masked());
    input.update(cx, |input, cx| input.set_text("token-REDACTED-example", cx));

    let value = info(cx, &input).value;
    assert!(!value.contains("REDACTED"), "the secret leaked: {value}");
    assert_eq!(
        value.chars().count(),
        "token-REDACTED-example".chars().count()
    );
}

#[gpui::test]
fn renaming_a_field_changes_what_it_is_announced_as(cx: &mut TestAppContext) {
    let (input, cx) = field(cx, |input| input.with_accessible_label("Key"));
    input.update(cx, |input, cx| {
        input.set_accessible_label("Header name", cx)
    });

    assert_eq!(info(cx, &input).label.as_deref(), Some("Header name"));
}
