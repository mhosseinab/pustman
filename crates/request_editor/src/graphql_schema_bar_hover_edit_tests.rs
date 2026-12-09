//! The schema hover card describes the text under the pointer, so an edit takes it
//! down rather than leaving it up until the pointer moves.

use gpui::{Focusable, Modifiers, point};
use ui::test_support::draw_window;

use crate::graphql_redesign_test_support::{countries_request, open_with_schema, settle};

#[gpui::test]
fn test_an_edit_hides_the_schema_hover_card(cx: &mut gpui::TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    cx.update(|window, cx| {
        let focus = editor.read(cx).query_input().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    settle(cx);
    cx.simulate_input("{ country");
    cx.simulate_keystrokes("escape");
    draw_window(cx);
    let caret = editor
        .read_with(cx, |editor, cx| {
            editor.query_input().read(cx).caret_bounds()
        })
        .expect("the query area painted its caret");
    let over_name = point(
        caret.left() - gpui::px(4.),
        caret.top() + caret.size.height / 2.,
    );
    cx.simulate_mouse_move(over_name, None, Modifiers::none());
    settle(cx);
    assert!(
        editor.read_with(cx, |editor, _| editor.schema_hover().is_some()),
        "hovering the field shows its card"
    );

    cx.simulate_input(" ");
    settle(cx);

    assert!(
        editor.read_with(cx, |editor, _| editor.schema_hover().is_none()),
        "the edit takes the card down"
    );
}
