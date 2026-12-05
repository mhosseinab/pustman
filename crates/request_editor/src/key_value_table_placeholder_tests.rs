//! The editable key/value table ends in an empty placeholder row (board 13:610) instead
//! of an "Add row" button: typing into it makes a real row and a fresh placeholder
//! appears under it.

use gpui::{AppContext, Context, Entity, IntoElement, Modifiers, Render, TestAppContext, Window};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use super::{KeyValueTable, KeyValueTableShape, PLACEHOLDER_ROW_SELECTOR};

struct TableHarness {
    table: Entity<KeyValueTable>,
}

impl Render for TableHarness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().size_full().child(self.table.clone())
    }
}

#[gpui::test]
fn test_typing_into_the_placeholder_row_adds_a_row_and_a_fresh_placeholder(
    cx: &mut TestAppContext,
) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (harness, cx) = cx.add_window_view(|_window, cx| TableHarness {
        table: cx.new(|cx| KeyValueTable::new(KeyValueTableShape::Editable, cx)),
    });
    let table = cx.read(|cx| harness.read(cx).table.clone());
    draw_window(cx);

    assert!(
        cx.read(|cx| table.read(cx).rows().is_empty()),
        "the placeholder row is not a row of the request"
    );
    assert!(
        cx.debug_bounds("Add row").is_none() && cx.debug_bounds("key-value-add-row").is_none(),
        "no Add row button under the table"
    );
    let placeholder = cx
        .debug_bounds(PLACEHOLDER_ROW_SELECTOR)
        .expect("the placeholder row paints");

    cx.simulate_click(placeholder.center(), Modifiers::none());
    draw_window(cx);
    cx.simulate_input("page");
    cx.run_until_parked();
    draw_window(cx);

    let rows = cx.read(|cx| table.read(cx).rows());
    assert_eq!(rows.len(), 1, "typing made one real row");
    assert_eq!(rows.first().map(|row| row.key.as_str()), Some("page"));

    let fresh = cx
        .debug_bounds(PLACEHOLDER_ROW_SELECTOR)
        .expect("a fresh placeholder row paints");
    assert!(
        fresh.top() > placeholder.top(),
        "the fresh placeholder sits under the new row: {fresh:?} vs {placeholder:?}"
    );

    // The caret stayed in the promoted row: more typing extends it, not a new row.
    cx.simulate_input("_size");
    cx.run_until_parked();
    let rows = cx.read(|cx| table.read(cx).rows());
    assert_eq!(rows.len(), 1, "the caret stayed in the promoted row");
    assert_eq!(rows.first().map(|row| row.key.as_str()), Some("page_size"));
}

#[gpui::test]
fn test_a_derived_table_draws_no_placeholder_row(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (_harness, cx) = cx.add_window_view(|_window, cx| TableHarness {
        table: cx.new(|cx| KeyValueTable::new(KeyValueTableShape::Derived, cx)),
    });
    draw_window(cx);
    assert!(
        cx.debug_bounds(PLACEHOLDER_ROW_SELECTOR).is_none(),
        "rows the URL owns cannot be added by typing"
    );
}
