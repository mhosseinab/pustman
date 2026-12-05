//! Board 13:610's table: a 32 px header band and 32 px rows, and a cell's content
//! stretches to the cell (a text field inside must not collapse to nothing).

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};

use crate::components::table::{
    TABLE_HEADER_SELECTOR, Table, TableColumn, TableRow, table_row_selector,
};
use crate::test_support::{draw_window, init_test};

struct Grid;

impl Render for Grid {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(600.)).child(
            Table::new("params")
                .column(TableColumn::new("Key").content_font())
                .column(TableColumn::new("Value"))
                .row(
                    TableRow::new("status")
                        .cell(div().debug_selector(|| "key-cell".to_owned()))
                        .cell(div()),
                ),
        )
    }
}

#[gpui::test]
fn test_header_and_rows_are_32_px_and_cells_stretch(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| Grid);
    draw_window(cx);
    let header = cx.debug_bounds(TABLE_HEADER_SELECTOR).expect("header");
    assert_eq!(header.size.height, px(32.));
    let row = cx
        .debug_bounds(Box::leak(table_row_selector(0).into_boxed_str()))
        .expect("row");
    assert_eq!(row.size.height, px(32.));
    let cell = cx.debug_bounds("key-cell").expect("cell content");
    assert!(
        cell.size.width > px(200.),
        "an unsized cell child fills its cell, got {:?}",
        cell.size.width
    );
}
