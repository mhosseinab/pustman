//! Up and Down typed in an argument's value box stay with the box: they do not move
//! the Explorer's selection away from the row being edited.

use gpui::{Entity, Focusable, VisualTestContext};
use ui::test_support::draw_window;

use super::ExplorerRow;
use crate::graphql_editor::GraphQlEditor;
use crate::graphql_redesign_test_support::{countries_request, open_with_schema, press, settle};

const CODE_ARGUMENT: &str = "code: ID! (argument)";

fn selected_label(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Option<String> {
    editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        explorer
            .selected_index()
            .and_then(|index| explorer.rows().get(index))
            .map(ExplorerRow::label)
    })
}

#[gpui::test]
fn test_up_and_down_in_the_value_box_keep_the_explorer_selection(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1600.)));
    editor.update(cx, |editor, cx| {
        editor.explorer().clone().update(cx, |explorer, cx| {
            explorer.expanded.insert(String::from("Query/country"));
            explorer.rebuild(cx);
        })
    });
    settle(cx);
    cx.update(|window, cx| {
        let focus = editor.read(cx).explorer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    for _ in 0..60 {
        if selected_label(&editor, cx).as_deref() == Some(CODE_ARGUMENT) {
            break;
        }
        press(cx, "down");
    }
    assert_eq!(selected_label(&editor, cx).as_deref(), Some(CODE_ARGUMENT));

    cx.update(|window, cx| {
        let focus = editor
            .read(cx)
            .explorer()
            .read(cx)
            .argument_value_input()
            .read(cx)
            .focus_handle(cx);
        window.focus(&focus, cx);
    });
    settle(cx);
    press(cx, "down");
    press(cx, "up");
    press(cx, "up");

    assert_eq!(
        selected_label(&editor, cx).as_deref(),
        Some(CODE_ARGUMENT),
        "the row being edited stays selected"
    );
}
