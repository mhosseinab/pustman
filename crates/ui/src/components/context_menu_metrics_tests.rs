//! Menu entries are 24 px rows (boards 11:877, 23:932).

use gpui::{TestAppContext, px};

use crate::components::context_menu::ContextMenu;
use crate::test_support::{draw_window, init_test};

#[gpui::test]
fn test_menu_entries_are_24_px_rows(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_menu, cx) = cx.add_window_view(|_, cx| {
        ContextMenu::new(cx)
            .entry("New Folder", |_, _, _| {})
            .entry("Rename", |_, _, _| {})
    });
    draw_window(cx);
    let row = cx.debug_bounds("Rename").expect("the entry draws");
    assert_eq!(row.size.height, px(24.));
}
