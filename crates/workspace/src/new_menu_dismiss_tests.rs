//! The "New" menu under the tab strip's "+" goes away when the user clicks elsewhere or
//! presses Escape, and the keyboard returns to the "+" button that opened it.

use gpui::{
    Context, Entity, IntoElement, Modifiers, ParentElement, Render, TestAppContext,
    VisualTestContext, Window, point, px,
};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use crate::new_menu::{NEW_MENU_BUTTON, NewMenu};

struct Host {
    new_menu: Entity<NewMenu>,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.new_menu.clone())
    }
}

/// A window with the "+" button, its menu opened by a click.
fn open_new_menu(cx: &mut TestAppContext) -> (Entity<NewMenu>, &mut VisualTestContext) {
    cx.update(init_test);
    let (host, cx) = cx.add_window_view(|_window, cx| Host {
        new_menu: cx.new(NewMenu::new),
    });
    let new_menu = cx.read(|cx| host.read(cx).new_menu.clone());
    draw_window(cx);
    let Some(button) = cx.debug_bounds(NEW_MENU_BUTTON) else {
        panic!("the + button must be on screen");
    };
    cx.simulate_click(button.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.read(|cx| new_menu.read(cx).is_open()),
        "the + opens the menu"
    );
    (new_menu, cx)
}

fn assert_closed_with_focus_on_button(new_menu: &Entity<NewMenu>, cx: &mut VisualTestContext) {
    assert!(
        !cx.read(|cx| new_menu.read(cx).is_open()),
        "the menu closed"
    );
    let button_focus = cx.read(|cx| new_menu.read(cx).focus_handle.clone());
    assert!(
        cx.update(|window, _| button_focus.is_focused(window)),
        "the keyboard is back on the + button"
    );
}

#[gpui::test]
fn test_new_tab_menu_closes_on_click_outside(cx: &mut TestAppContext) {
    let (new_menu, cx) = open_new_menu(cx);

    cx.simulate_click(point(px(700.), px(500.)), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    assert_closed_with_focus_on_button(&new_menu, cx);
}

#[gpui::test]
fn test_new_tab_menu_closes_on_escape(cx: &mut TestAppContext) {
    let (new_menu, cx) = open_new_menu(cx);

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    draw_window(cx);

    assert_closed_with_focus_on_button(&new_menu, cx);
}
