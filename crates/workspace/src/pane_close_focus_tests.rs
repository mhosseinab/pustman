//! Closing the focused tab moves focus to the pane, never leaving it on a field that is
//! no longer drawn.

use gpui::{
    App, Context, FocusHandle, IntoElement, ParentElement, Render, SharedString, TestAppContext,
    Window,
};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use crate::item::Item;
use crate::{Workspace, init};

struct FieldItem {
    field: FocusHandle,
}

impl Render for FieldItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.field).child(Label::new("field"))
    }
}

impl Item for FieldItem {
    fn tab_title(&self, _cx: &App) -> SharedString {
        SharedString::new_static("request")
    }
}

#[gpui::test]
fn test_closing_the_focused_tab_moves_focus_to_the_pane(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let pane = cx.read(|cx| workspace.read(cx).center_pane().clone());
    let item = cx.update(|_, cx| {
        cx.new(|cx| FieldItem {
            field: cx.focus_handle(),
        })
    });
    let item_id = item.entity_id();
    let field = cx.read(|cx| item.read(cx).field.clone());
    pane.update(cx, |pane, cx| pane.add_tab_item(item, cx));
    draw_window(cx);
    cx.update(|window, cx| window.focus(&field, cx));
    draw_window(cx);

    cx.update(|window, cx| {
        pane.update(cx, |pane, cx| pane.request_close_tab(item_id, window, cx));
    });
    draw_window(cx);

    let pane_focused = cx.update(|window, cx| pane.read(cx).focus_handle.is_focused(window));
    assert!(pane_focused, "focus moved to the pane");
    assert!(!cx.update(|window, _| field.is_focused(window)));
}
