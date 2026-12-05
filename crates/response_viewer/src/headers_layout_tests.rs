//! The Headers table follows the Figma board "Response — Headers" (20:3837): a pinned
//! Name column, with the value taking the rest of the row.

use gpui::TestAppContext;
use http_engine::Header;
use ui::test_support::{draw_window, init_test};

use super::HeadersView;
use crate::table_cells::column_heading_selector;

#[gpui::test]
fn test_the_name_column_is_pinned_and_the_value_takes_the_rest(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (view, cx) = cx.add_window_view(|_, cx| HeadersView::new(cx));
    let headers = vec![Header::new("content-type", "application/json")];
    view.update(cx, |view, cx| view.set_headers(&headers, cx));
    draw_window(cx);

    let name = cx
        .debug_bounds(column_heading_selector("Name").leak())
        .expect("the Name heading is drawn");
    let value = cx
        .debug_bounds(column_heading_selector("Value").leak())
        .expect("the Value heading is drawn");
    assert_eq!(name.size.width, gpui::px(224.), "the Name column is pinned");
    assert!(
        value.size.width > name.size.width,
        "the value column takes the rest of the row: name {name:?}, value {value:?}"
    );
}
