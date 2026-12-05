//! The [`TextArea`] hooks an editor assist builds on: the edit event carrying the caret,
//! a range replace that leaves the caret after the insert, and the geometry queries
//! (offset under a point, caret bounds) read from the last painted layout.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Entity, Focusable, TestAppContext, VisualTestContext, point, px};
use ui::test_support::{draw_window, init_test};

use super::{TextArea, TextAreaEvent};
use crate::init;

/// A window with one text area holding `text`, drawn and focused, ready for input.
fn focused_text_area<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<TextArea>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (area, cx) = cx.add_window_view(|window, cx| {
        let mut area = TextArea::new(window, cx);
        area.set_text(text, cx);
        area
    });
    draw_window(cx);
    let focus_handle = cx.read(|cx| area.read_with(cx, |area, cx| area.focus_handle(cx)));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);
    (area, cx)
}

#[gpui::test]
fn typing_emits_edit_event_with_caret_offset(cx: &mut TestAppContext) {
    let (area, cx) = focused_text_area(cx, "ab");
    let events = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&area, move |_, event: &TextAreaEvent, _| {
            events.borrow_mut().push(*event);
        })
        .detach();
    });

    cx.simulate_input("{{x");
    cx.run_until_parked();

    assert_eq!(
        events.borrow().last(),
        Some(&TextAreaEvent::Edited { caret: 5 }),
        "the last keystroke reports the caret after it"
    );
    assert_eq!(events.borrow().len(), 3, "one event per typed character");
}

#[gpui::test]
fn replace_range_keeps_caret_after_insert(cx: &mut TestAppContext) {
    let (area, cx) = focused_text_area(cx, "{{to}} tail");

    cx.update(|window, cx| {
        area.update(cx, |area, cx| area.replace_range(2..4, "token", window, cx))
    });

    let (text, selection) =
        cx.read(|cx| area.read_with(cx, |area, _| (area.text(), area.selected_range())));
    assert_eq!(text, "{{token}} tail");
    assert_eq!(
        selection,
        7..7,
        "the caret sits right after the inserted name"
    );
}

#[gpui::test]
fn offset_for_point_maps_to_byte_offset(cx: &mut TestAppContext) {
    let (area, cx) = focused_text_area(cx, "first\nsecond");

    let bounds = cx.update(|_, cx| area.read(cx).painted_bounds().expect("painted"));
    // One caret row and a half down: the middle of the second line.
    let row = cx
        .read(|cx| area.read_with(cx, |area, _| area.caret_bounds()))
        .expect("caret bounds after paint")
        .size
        .height;
    let on_second_line = point(bounds.left() + px(1.), bounds.top() + row * 1.5);
    let outside = point(bounds.right() + px(10.), bounds.top());

    let (hit, miss) = cx.read(|cx| {
        area.read_with(cx, |area, _| {
            (
                area.offset_for_point(on_second_line),
                area.offset_for_point(outside),
            )
        })
    });
    assert_eq!(hit, Some(6), "the second line's start is byte 6");
    assert_eq!(miss, None, "a point off the area hovers nothing");
}

#[gpui::test]
fn caret_bounds_follow_the_caret(cx: &mut TestAppContext) {
    let (area, cx) = focused_text_area(cx, "one\ntwo");

    let bounds = cx.update(|_, cx| area.read(cx).painted_bounds().expect("painted"));
    let at_end = cx
        .read(|cx| area.read_with(cx, |area, _| area.caret_bounds()))
        .expect("caret bounds after paint");
    // The row height is the area's own text style, not the window default.
    let row = at_end.size.height;
    assert!(row > px(0.), "the caret is one row high");
    assert_eq!(at_end.top(), bounds.top() + row, "caret on line two");
    assert!(at_end.left() > bounds.left(), "caret after the text `two`");

    cx.update(|window, cx| area.update(cx, |area, cx| area.replace_range(0..0, "", window, cx)));
    draw_window(cx);
    let at_start = cx
        .read(|cx| area.read_with(cx, |area, _| area.caret_bounds()))
        .expect("caret bounds after repaint");
    assert_eq!(at_start.top(), bounds.top(), "caret moved to line one");
    assert_eq!(at_start.left(), bounds.left(), "caret at the text start");
}
