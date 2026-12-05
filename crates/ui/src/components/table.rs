//! A data table: columns, a header row and rows of cells, drawn as one boxed grid —
//! a border around the table, a separator line under every band and between every
//! column (the design reference's `KeyValueRow`, `docs/design/workbench_blueprint.svg`).
//!
//! The table lays things out; it does not own them. A params table passes toggle and text
//! cells, a response-headers table passes labels, and a long one is virtualized by putting
//! the rows in a [`crate::List`] instead. Column widths are `AbsoluteLength`s so a fixed
//! column (the "enabled" box) never squeezes the text column next to it.

use gpui::{
    AbsoluteLength, AnyElement, App, ElementId, Hsla, InteractiveElement, IntoElement, Keystroke,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::ActiveTheme;

use crate::color::Color;
use crate::components::button::ClickHandler;
use crate::components::label::{Label, LabelSize};
use crate::components::toggle::ACTIVATION_CONTEXT;
use crate::components::tooltip::Tooltip;
use crate::h_flex;
use crate::spacing::DynamicSpacing;
use crate::typography::StyledTypography;
use crate::v_flex;

/// The debug key the table's grid paints under — the test hook that lets a test
/// measure the boxed grid (`VisualTestContext::debug_bounds`, the
/// [`crate::components::toggle::toggle_label_selector`] pattern).
pub const TABLE_GRID_SELECTOR: &str = "table-grid";

/// The debug key the header band paints under — the test hook that lets a test measure
/// the grid's inner edges.
pub const TABLE_HEADER_SELECTOR: &str = "table-header";

/// The debug key one column header's cell paints under — the test hook that lets a
/// test read the header text a table paints and measure its size.
pub fn table_header_selector(label: &str) -> String {
    format!("table-header-{label}")
}

/// The debug key one row paints under, by its position in the table.
pub fn table_row_selector(index: usize) -> String {
    format!("table-row-{index}")
}

/// The debug key of the focus ring a focused input cell draws on its own edge.
pub const TABLE_CELL_FOCUS_RING_SELECTOR: &str = "table-cell-focus-ring";

/// The hover group every row paints under: a cell control that shows only while its
/// row is hovered (the key/value table's remove button, board 13:610) uses
/// `.visible_on_hover(TABLE_ROW_GROUP)`. GPUI resolves a group name to the innermost
/// ancestor carrying it, so one name serves every row.
pub const TABLE_ROW_GROUP: &str = "table-row";

/// One column: what it is called and how wide it is.
#[derive(Clone, Debug)]
pub struct TableColumn {
    label: SharedString,
    width: Option<AbsoluteLength>,
    content_font: bool,
}

impl TableColumn {
    /// A column that takes an equal share of what is left.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            width: None,
            content_font: false,
        }
    }

    /// Draw the column's cells in the content (monospace) font: keys and values are
    /// content, descriptions are chrome (board 13:610).
    pub fn content_font(mut self) -> Self {
        self.content_font = true;
        self
    }

    /// Pin the column's width (the "enabled" checkbox column, a method badge).
    pub fn width(mut self, width: impl Into<AbsoluteLength>) -> Self {
        self.width = Some(width.into());
        self
    }
}

/// One row: a stable id, the cells in column order, and what clicking the row does.
pub struct TableRow {
    id: ElementId,
    cells: Vec<AnyElement>,
    /// The cell drawing the focus ring on its own edge (see [`TableRow::input_cell`]).
    focused_cell: Option<usize>,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

impl TableRow {
    /// An empty row identified by `id`. Ids must be stable across reorders so focus and
    /// hover do not jump to the wrong row.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            cells: Vec::new(),
            focused_cell: None,
            disabled: false,
            on_click: None,
        }
    }

    /// Append one cell.
    pub fn cell(mut self, cell: impl IntoElement) -> Self {
        self.cells.push(cell.into_any_element());
        self
    }

    /// Append a cell hosting a text field. The field carries no padding or focus ring
    /// of its own: it fills the cell, its text starts at the cell's padding, and while
    /// `focused` the ring is the cell's own edge (board 13:610), not a box inset in it.
    pub fn input_cell(mut self, cell: impl IntoElement, focused: bool) -> Self {
        if focused {
            self.focused_cell = Some(self.cells.len());
        }
        self.cells.push(cell.into_any_element());
        self
    }

    /// Append several cells, in column order.
    pub fn cells(mut self, cells: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.cells
            .extend(cells.into_iter().map(|cell| cell.into_any_element()));
        self
    }

    /// Make the whole row clickable.
    pub fn on_click(
        mut self,
        handler: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }

    /// Grey the row out and make it inert. The row's own handler is dropped, and the row
    /// swallows clicks and Enter/Space before they reach the cells: cells are opaque
    /// [`AnyElement`]s the table cannot switch off from the outside, so a disabled row
    /// blocks their activation at its own border. Build cell controls with
    /// [`crate::Disableable::disabled`] as well, so they draw as disabled and leave the
    /// tab order (a disabled row blocks activation but not focus).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// A table of rows under a header.
#[derive(IntoElement)]
pub struct Table {
    id: ElementId,
    columns: Vec<TableColumn>,
    rows: Vec<TableRow>,
    striped: bool,
}

impl Table {
    /// An empty table with no columns.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            columns: Vec::new(),
            rows: Vec::new(),
            striped: false,
        }
    }

    /// Add a column, left to right.
    pub fn column(mut self, column: TableColumn) -> Self {
        self.columns.push(column);
        self
    }

    /// Add a row, top to bottom.
    pub fn row(mut self, row: TableRow) -> Self {
        self.rows.push(row);
        self
    }

    /// Give every other row a slightly raised background, so wide rows are easy to follow.
    pub fn striped(mut self, striped: bool) -> Self {
        self.striped = striped;
        self
    }
}

impl RenderOnce for Table {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors();
        let columns = self.columns;
        let column_count = columns.len();
        let row_count = self.rows.len();
        let table_id = self.id.clone();

        let header = h_flex()
            .w_full()
            .debug_selector(|| String::from(TABLE_HEADER_SELECTOR))
            .font_ui(cx)
            // Board 13:610: a 32 px header band on the panel fill, cells padded 8 px
            // with no gap between them (the grid lines are the separation).
            .h(DynamicSpacing::Base32.rems(cx))
            .bg(colors.panel_background)
            .border_b_1()
            .border_color(colors.border_variant)
            .children(columns.iter().enumerate().map(|(index, column)| {
                div()
                    .id((table_id.clone(), format!("header-{index}")))
                    // The header label truncates, so its tooltip carries the full value.
                    .tooltip(Tooltip::text(column.label.clone()).builder())
                    .h_full()
                    .flex()
                    .items_center()
                    .px(DynamicSpacing::Base08.rems(cx))
                    .min_w_0()
                    .map(|this| match column.width {
                        Some(width) => this.w(width),
                        None => this.flex_1(),
                    })
                    .map(|this| {
                        grid_line_before_last(this, index, column_count, colors.border_variant)
                    })
                    // The hook measures the header text, not the 32 px band around it.
                    .child(
                        div()
                            .debug_selector(|| table_header_selector(&column.label))
                            .flex_1()
                            .min_w_0()
                            .child(
                                Label::new(column.label.clone())
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .truncate(),
                            ),
                    )
            }));

        let rows = self.rows.into_iter().enumerate().map(|(index, row)| {
            let striped = self.striped && index % 2 == 1;
            let last_row = index + 1 == row_count;
            let disabled = row.disabled;
            let on_click = row.on_click;
            let focused_cell = row.focused_cell;
            h_flex()
                .id(row.id)
                .debug_selector(|| table_row_selector(index))
                .group(TABLE_ROW_GROUP)
                .w_full()
                .font_ui(cx)
                // Rows are 32 px like the header (board 13:610); taller content grows them.
                .min_h(DynamicSpacing::Base32.rems(cx))
                .items_stretch()
                // The last row closes on the table's own border instead of doubling it.
                .map(|this| {
                    if last_row {
                        this
                    } else {
                        this.border_b_1().border_color(colors.border_variant)
                    }
                })
                .map(|this| {
                    if striped {
                        this.bg(colors.panel_background)
                    } else {
                        this
                    }
                })
                .map(|this| {
                    if disabled {
                        // Cells are opaque AnyElements the table cannot switch off from
                        // the outside, so a disabled row swallows activation at its own
                        // border: capture runs outer-first, and stopping propagation keeps
                        // clicks and Enter/Space from ever reaching cell content.
                        this.opacity(0.5)
                            .capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
                            .capture_any_mouse_up(|_, _, cx| cx.stop_propagation())
                            .capture_key_down(|event, _, cx| {
                                if is_activation_key(&event.keystroke) {
                                    cx.stop_propagation();
                                }
                            })
                            .capture_key_up(|event, _, cx| {
                                if is_activation_key(&event.keystroke) {
                                    cx.stop_propagation();
                                }
                            })
                    } else {
                        this.hover(|style| style.bg(colors.ghost_element_hover))
                    }
                })
                .map(|this| {
                    // A disabled row is inert (see [`TableRow::disabled`]), and a clickable
                    // row must be reachable without the mouse: it keeps a focus handle per
                    // row id, and Enter or Space pressed and released runs the same handler
                    // as a click — once per press, never on key auto-repeat.
                    if disabled {
                        this
                    } else if let Some(on_click) = on_click {
                        this.cursor_pointer()
                            .role(gpui::Role::Row)
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| {
                                style.border_color(cx.theme().colors().border_focused)
                            })
                            .key_context(ACTIVATION_CONTEXT)
                            .on_click(move |event, window, cx| {
                                cx.stop_propagation();
                                on_click(event, window, cx);
                            })
                    } else {
                        this
                    }
                })
                .children(row.cells.into_iter().zip(columns.iter()).enumerate().map(
                    |(index, (cell, column))| {
                        // A column flex: the cell's content is centred vertically in
                        // the 32 px row and still stretches to the cell's width (a
                        // text field inside must not collapse to its content).
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .px(DynamicSpacing::Base08.rems(cx))
                            .when(column.content_font, |this| this.font_buffer(cx))
                            .map(|this| match column.width {
                                Some(width) => this.w(width),
                                None => this.flex_1(),
                            })
                            .map(|this| {
                                grid_line_before_last(
                                    this,
                                    index,
                                    column_count,
                                    colors.border_variant,
                                )
                            })
                            .child(cell)
                            .when(focused_cell == Some(index), |this| {
                                // An overlay, so the ring never shifts the cell's text.
                                // It covers the grid line under the cell (and the one to
                                // its right) instead of sitting beside it: a ring next to
                                // a border reads as a doubled line (the last row's ring
                                // over the table's own bottom border most of all).
                                let has_right_line = index + 1 < column_count;
                                this.relative().child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .bottom(-gpui::px(1.))
                                        .map(|ring| {
                                            if has_right_line {
                                                ring.right(-gpui::px(1.))
                                            } else {
                                                ring.right_0()
                                            }
                                        })
                                        .border_1()
                                        .border_color(colors.border_focused)
                                        .debug_selector(|| {
                                            TABLE_CELL_FOCUS_RING_SELECTOR.to_string()
                                        }),
                                )
                            })
                    },
                ))
        });

        v_flex()
            .id(self.id)
            .debug_selector(|| String::from(TABLE_GRID_SELECTOR))
            .font_ui(cx)
            .w_full()
            .border_1()
            .border_color(colors.border_variant)
            .rounded_sm()
            .child(header)
            .children(rows)
    }
}

/// The vertical grid line between this cell and the next: the last cell in a row has
/// no neighbour, and the table's own border closes that side.
fn grid_line_before_last<T: Styled>(cell: T, index: usize, column_count: usize, color: Hsla) -> T {
    if index + 1 < column_count {
        cell.border_r_1().border_color(color)
    } else {
        cell
    }
}

/// Enter or Space with no modifiers — the keys GPUI turns into a click on the focused
/// control. A disabled row must not let them through to its cells.
fn is_activation_key(keystroke: &Keystroke) -> bool {
    matches!(keystroke.key.as_str(), "enter" | "space") && !keystroke.modifiers.modified()
}

#[cfg(test)]
#[path = "table_metrics_tests.rs"]
mod metrics_tests;
