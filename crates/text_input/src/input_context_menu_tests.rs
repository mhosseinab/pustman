//! The single-line field's right-click menu: what it offers and when, that its entries
//! run the keyboard's own actions, and where a right-click leaves the caret.

use gpui::{
    ClipboardItem, Context, Entity, Focusable, Modifiers, MouseButton, Pixels, Point,
    TestAppContext, VisualTestContext, Window, point,
};
use ui::test_support::{draw_window, init_test};

use super::TextInput;
use crate::field_menu::{
    COPY_ENTRY, CUT_ENTRY, PASTE_ENTRY, REDO_ENTRY, SELECT_ALL_ENTRY, UNDO_ENTRY,
};
use crate::init;

/// An obviously fake fixture secret.
const FAKE_SECRET: &str = "token-REDACTED-example";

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
    (input, cx)
}

fn select(input: &Entity<TextInput>, range: std::ops::Range<usize>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.state.select_range(range, false, window, cx);
        })
    });
    draw_window(cx);
}

/// The point over byte `offset` of the painted text.
fn point_at(input: &Entity<TextInput>, offset: usize, cx: &VisualTestContext) -> Point<Pixels> {
    cx.read(|cx| {
        input.read_with(cx, |input, _| {
            let Some(bounds) = input.last_bounds.get() else {
                panic!("the field was painted");
            };
            let layout = input.last_layout.borrow();
            let Some(line) = layout.as_ref() else {
                panic!("the field was shaped");
            };
            point(bounds.left() + line.x_for_index(offset), bounds.center().y)
        })
    })
}

fn right_click(position: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn entries(input: &Entity<TextInput>, cx: &VisualTestContext) -> Vec<(String, bool)> {
    cx.read(|cx| {
        let Some(menu) = input.read(cx).context_menu() else {
            panic!("the menu is open");
        };
        menu.read(cx)
            .entries()
            .into_iter()
            .map(|(label, enabled)| (label.to_string(), enabled))
            .collect()
    })
}

fn click_entry(label: &'static str, cx: &mut VisualTestContext) {
    let Some(bounds) = cx.debug_bounds(label) else {
        panic!("the {label} entry is on screen");
    };
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn expected(enabled: [bool; 6]) -> Vec<(String, bool)> {
    [
        UNDO_ENTRY,
        REDO_ENTRY,
        CUT_ENTRY,
        COPY_ENTRY,
        PASTE_ENTRY,
        SELECT_ALL_ENTRY,
    ]
    .into_iter()
    .zip(enabled)
    .map(|(label, enabled)| (label.to_string(), enabled))
    .collect()
}

#[gpui::test]
fn test_right_click_opens_the_menu_with_entries_enabled_by_what_they_can_do(
    cx: &mut TestAppContext,
) {
    cx.write_to_clipboard(ClipboardItem::new_string(String::from("pasted")));
    let (input, cx) = open_input(cx, "hello world", TextInput::new);
    select(&input, 0..5, cx);

    right_click(point_at(&input, 2, cx), cx);

    // Undo/Redo: no history after `set_text`. Cut/Copy: a selection. Paste: a clipboard.
    assert_eq!(
        entries(&input, cx),
        expected([false, false, true, true, true, true])
    );
}

#[gpui::test]
fn test_a_read_only_field_offers_only_copy_and_select_all(cx: &mut TestAppContext) {
    cx.write_to_clipboard(ClipboardItem::new_string(String::from("pasted")));
    let (input, cx) = open_input(cx, "hello world", TextInput::new);
    cx.update(|_, cx| input.update(cx, |input, cx| input.set_read_only(true, cx)));
    select(&input, 0..5, cx);

    right_click(point_at(&input, 2, cx), cx);

    assert_eq!(
        entries(&input, cx),
        expected([false, false, false, true, false, true])
    );
}

#[gpui::test]
fn test_copy_and_paste_from_the_menu_round_trip_through_the_clipboard(cx: &mut TestAppContext) {
    let (input, cx) = open_input(cx, "hello world", TextInput::new);
    select(&input, 0..5, cx);

    right_click(point_at(&input, 2, cx), cx);
    click_entry(COPY_ENTRY, cx);
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(String::from("hello"))
    );
    assert!(
        cx.read(|cx| input.read(cx).context_menu().is_none()),
        "running an entry closes the menu"
    );

    let end = cx.read(|cx| input.read(cx).text().len());
    right_click(point_at(&input, end, cx), cx);
    click_entry(PASTE_ENTRY, cx);
    assert_eq!(
        cx.read(|cx| input.read(cx).text()),
        "hello worldhello",
        "Paste ran the field's own paste at the caret the right-click placed"
    );
    assert!(
        cx.update(|window, cx| input.read(cx).focus_handle(cx).is_focused(window)),
        "the keyboard is back in the field"
    );
}

#[gpui::test]
fn test_right_click_outside_the_selection_moves_the_caret_and_inside_keeps_it(
    cx: &mut TestAppContext,
) {
    let (input, cx) = open_input(cx, "hello world", TextInput::new);
    select(&input, 0..5, cx);

    right_click(point_at(&input, 3, cx), cx);
    assert_eq!(cx.read(|cx| input.read(cx).selected_range()), 0..5);
    cx.simulate_keystrokes("escape");
    draw_window(cx);

    right_click(point_at(&input, 8, cx), cx);
    assert_eq!(cx.read(|cx| input.read(cx).selected_range()), 8..8);
}

#[gpui::test]
fn test_a_masked_field_disables_copy_and_cut(cx: &mut TestAppContext) {
    let (input, cx) = open_input(cx, FAKE_SECRET, |window, cx| {
        TextInput::new(window, cx).with_masked()
    });
    let length = FAKE_SECRET.len();
    select(&input, 0..length, cx);

    right_click(point_at(&input, 1, cx), cx);

    let entries = entries(&input, cx);
    assert!(entries.contains(&(COPY_ENTRY.to_string(), false)));
    assert!(entries.contains(&(CUT_ENTRY.to_string(), false)));
}

#[gpui::test]
fn test_shift_f10_opens_the_menu_at_the_caret(cx: &mut TestAppContext) {
    let (input, cx) = open_input(cx, "hello", TextInput::new);

    cx.simulate_keystrokes("shift-f10");
    cx.run_until_parked();
    draw_window(cx);

    assert!(cx.read(|cx| input.read(cx).context_menu().is_some()));
    assert!(
        cx.debug_bounds(SELECT_ALL_ENTRY).is_some(),
        "the menu is drawn"
    );
}
