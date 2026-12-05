//! Text fields in the key/value table carry no padding of their own (board 13:610):
//! in the Key, Value and Description columns the text and the caret start at the cell's
//! own padding, sit centred in the row, and the focus ring is the cell's edge.

use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, Render, TestAppContext, Window, px,
};
use text_input::TextInput;
use ui::TABLE_CELL_FOCUS_RING_SELECTOR;
use ui::components::table::{table_header_selector, table_row_selector};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use super::{KeyValueTable, KeyValueTableShape, RowField};
use api_model::KeyValue;

struct TableHarness {
    table: Entity<KeyValueTable>,
}

impl Render for TableHarness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().size_full().child(self.table.clone())
    }
}

fn header_label(field: RowField) -> &'static str {
    match field {
        RowField::Key => "Key",
        RowField::Value => "Value",
        RowField::Description => "Description",
    }
}

#[gpui::test]
fn test_every_cell_field_starts_its_text_and_caret_at_the_cells_own_padding(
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
    cx.update(|window, cx| {
        table.update(cx, |table, cx| {
            table.set_rows(
                vec![KeyValue {
                    key: String::new(),
                    value: None,
                    description: None,
                    enabled: true,
                    extra: Default::default(),
                }],
                window,
                cx,
            )
        })
    });
    draw_window(cx);

    let inputs: Vec<(RowField, Entity<TextInput>)> = cx
        .read(|cx| table.read(cx).cell_inputs())
        .into_iter()
        .take(3)
        .collect();
    assert_eq!(
        inputs.len(),
        3,
        "one empty row has Key, Value and Description"
    );
    // `debug_bounds` takes a static key; leaking the built one is fine for a test.
    let row = cx
        .debug_bounds(table_row_selector(0).leak())
        .expect("the first row paints");

    let mut text_tops = Vec::new();
    for (field, input) in inputs {
        let label = header_label(field);
        // The header text sits at the cell's padding; a body cell's content does too.
        let content_x = cx
            .debug_bounds(table_header_selector(label).leak())
            .expect("the column header paints")
            .origin
            .x;

        cx.update(|window, cx| {
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        draw_window(cx);

        let (text, caret) = cx.read(|cx| {
            let input = input.read(cx);
            (input.text_bounds(), input.caret_bounds())
        });
        let text = text.expect("the text line was laid out");
        let caret = caret.expect("the focused empty field laid out its caret");
        assert_eq!(
            text.origin.x, content_x,
            "{label}: the text starts at the cell's own padding, not inset further"
        );
        assert_eq!(
            caret.origin.x, text.origin.x,
            "{label}: the caret in the empty field sits on the placeholder's first letter"
        );
        let row_middle = row.origin.y + row.size.height / 2.;
        let text_middle = text.origin.y + text.size.height / 2.;
        assert!(
            (row_middle - text_middle).abs() <= px(1.),
            "{label}: the text is centred in the row ({text_middle:?} vs {row_middle:?})"
        );
        text_tops.push(text.origin.y);

        let ring = cx
            .debug_bounds(TABLE_CELL_FOCUS_RING_SELECTOR)
            .expect("the focused cell draws its ring");
        assert_eq!(
            ring.origin.x + cx.update(|_, cx| DynamicSpacing::Base08.px(cx)),
            content_x,
            "{label}: the focus ring is the cell's edge, not a box inset in it"
        );
        assert!(
            ring.size.height >= row.size.height - px(1.),
            "{label}: the ring spans the row's full height"
        );
    }
    assert!(
        text_tops.windows(2).all(|pair| pair[0] == pair[1]),
        "Key, Value and Description text share one line box: {text_tops:?}"
    );
}
