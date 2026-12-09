//! The value cell's suggestion keystrokes (REQ-HTTP-03): Up/Down move the highlight
//! through that header's common values and Escape closes the list, keeping what the user
//! typed — the same flow the key cell has, which `headers_suggestion_tests` covers — and
//! the keystroke hint is drawn under the open list.
//!
//! The hint's muted colour is not asserted here: GPUI's test support exposes layout but
//! not text colours (see `headers_suggestion_tests`' module docs).

use std::collections::BTreeMap;

use api_model::{HttpRequest, KeyValue};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::{SUGGESTION_HINT, SUGGESTION_HINT_SELECTOR};
use crate::RequestEditor;
use crate::key_value_table::RowField;

/// A Content-Type header row with no value yet.
fn request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("https://example.com/items");
    request.headers = vec![KeyValue {
        key: String::from("Content-Type"),
        value: None,
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    }];
    request
}

/// A request tab with the Headers tab open, "app" typed into the row's value cell so
/// its Content-Type values are suggested.
fn open_with_value_suggestions(
    cx: &mut TestAppContext,
) -> (Entity<RequestEditor>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request(), window, cx));
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    let tab = cx
        .debug_bounds("request-tab-headers")
        .expect("the Headers tab is in the request tab strip");
    cx.simulate_click(tab.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    let table =
        cx.read(|cx| editor.read_with(cx, |editor, cx| editor.headers().read(cx).table().clone()));
    let Some(row_id) = cx.read(|cx| table.read(cx).row_ids().first().copied()) else {
        panic!("the request opens on one header row");
    };
    cx.update(|window, cx| {
        table.update(cx, |table, cx| {
            table.focus_cell(row_id, RowField::Value, window, cx)
        })
    });
    draw_window(cx);
    cx.simulate_input("app");
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        value_suggestions_shown(cx),
        "typing a value prefix in a Content-Type row opens its value suggestions"
    );
    (editor, cx)
}

fn value_suggestions_shown(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds("header-value-suggestions").is_some()
}

fn first_value(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) -> Option<String> {
    cx.read(|cx| {
        editor.read_with(cx, |editor, cx| {
            editor
                .headers()
                .read(cx)
                .rows(cx)
                .first()
                .and_then(|row| row.value.clone())
        })
    })
}

fn press(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_down_in_a_value_cell_moves_to_the_next_value_and_enter_accepts_it(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_value_suggestions(cx);
    press("down enter", cx);
    assert_eq!(
        first_value(&editor, cx).as_deref(),
        Some("application/x-www-form-urlencoded"),
        "Down moves past application/json to the next Content-Type value"
    );
    assert!(!value_suggestions_shown(cx));
}

#[gpui::test]
fn test_up_in_a_value_cell_wraps_to_the_last_matching_value(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_value_suggestions(cx);
    press("up enter", cx);
    assert_eq!(
        first_value(&editor, cx).as_deref(),
        Some("application/octet-stream"),
        "Up from the first value wraps to the last value starting with what was typed"
    );
}

#[gpui::test]
fn test_escape_in_a_value_cell_closes_the_list_and_keeps_the_typed_value(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_value_suggestions(cx);
    press("down escape", cx);
    assert!(!value_suggestions_shown(cx), "Escape closes the value list");
    assert_eq!(
        first_value(&editor, cx).as_deref(),
        Some("app"),
        "and leaves exactly what the user typed in the value cell"
    );
}

#[gpui::test]
fn test_the_keystroke_hint_is_drawn_under_the_open_suggestion_list(cx: &mut TestAppContext) {
    let (_editor, cx) = open_with_value_suggestions(cx);
    assert!(SUGGESTION_HINT.starts_with("Up/Down choose"));
    let hint = cx
        .debug_bounds(SUGGESTION_HINT_SELECTOR)
        .expect("the open list draws its keystroke hint");
    let last_row = cx
        .debug_bounds("suggestion-application/octet-stream")
        .expect("the last matching value is listed");
    let list = cx
        .debug_bounds("header-value-suggestions")
        .expect("the list is on screen");
    assert!(
        hint.origin.y >= last_row.origin.y + last_row.size.height,
        "the hint sits under the last suggestion: hint {hint:?}, last row {last_row:?}"
    );
    assert!(
        hint.size.height > gpui::px(0.) && list.contains(&hint.center()),
        "the hint takes room inside the list's frame: hint {hint:?}, list {list:?}"
    );

    press("escape", cx);
    assert!(
        cx.debug_bounds(SUGGESTION_HINT_SELECTOR).is_none(),
        "the hint leaves with the list"
    );
}
