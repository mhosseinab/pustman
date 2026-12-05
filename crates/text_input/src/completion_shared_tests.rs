//! The shared trigger: `trigger_at` is the one implementation of the `{{` rules,
//! readable from plain text and a caret, and `Completion::replacing` writes its text as
//! given in one undoable edit.

use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::{Completion, trigger_at};
use crate::init;
use crate::input::{TextInput, Undo};

#[test]
fn trigger_at_reads_the_name_on_both_sides_of_the_caret() {
    let text = "x {{a {{tok|en}} y".replace('|', "");
    let completion = trigger_at(&text, "x {{a {{tok".len()).expect("`{{tok` is a trigger");
    assert_eq!(completion.query(), "tok", "the nearest `{{` wins");
    assert_eq!(
        &text[completion.replace_range().clone()],
        "token",
        "the range spans the whole name"
    );
    assert_eq!(completion.anchor_offset(), "x {{a ".len());
    assert!(
        trigger_at("{{a b", 5).is_none(),
        "a space ends the partial name"
    );
    assert!(
        trigger_at("{{a", 99).is_none(),
        "a caret past the text is no trigger, not a panic"
    );
}

fn focused_input<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<TextInput>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (input, cx) = cx.add_window_view(|window, cx| {
        let mut input = TextInput::new(window, cx);
        input.set_text(text, cx);
        input
    });
    draw_window(cx);
    let focus_handle = cx.read(|cx| input.read_with(cx, |input, cx| input.focus_handle(cx)));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);
    (input, cx)
}

#[gpui::test]
fn a_plain_replacement_writes_its_text_as_one_undo_step(cx: &mut TestAppContext) {
    let (input, cx) = focused_input(cx, "query.c}}");

    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.insert_completion(&Completion::replacing(6..7), "country", window, cx);
        });
    });
    let (text, caret) = cx.read(|cx| {
        let input = input.read(cx);
        (input.text(), input.selected_range().start)
    });
    assert_eq!(
        text, "query.country}}",
        "a plain replacement adds no braces and keeps the ones behind it"
    );
    assert_eq!(
        caret,
        "query.country".len(),
        "the caret lands after the text"
    );

    cx.dispatch_action(Undo);
    assert_eq!(
        cx.read(|cx| input.read(cx).text()),
        "query.c}}",
        "one undo restores the text before the replacement"
    );
}
