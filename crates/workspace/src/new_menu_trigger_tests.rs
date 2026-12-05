//! A click on the "+" while its menu is open closes the menu and leaves it closed.

use gpui::{
    Context, Entity, IntoElement, Modifiers, ParentElement, Render, TestAppContext,
    VisualTestContext, Window,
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

fn click_plus(cx: &mut VisualTestContext) {
    let Some(button) = cx.debug_bounds(NEW_MENU_BUTTON) else {
        panic!("the + button must be on screen");
    };
    cx.simulate_click(button.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_clicking_the_trigger_of_an_open_menu_closes_it(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (host, cx) = cx.add_window_view(|_window, cx| Host {
        new_menu: cx.new(NewMenu::new),
    });
    let new_menu = cx.read(|cx| host.read(cx).new_menu.clone());
    draw_window(cx);

    click_plus(cx);
    assert!(
        cx.read(|cx| new_menu.read(cx).is_open()),
        "the + opens the menu"
    );

    click_plus(cx);
    assert!(
        !cx.read(|cx| new_menu.read(cx).is_open()),
        "a click on the + of the open menu closes it and leaves it closed"
    );
    let button_focus = cx.read(|cx| new_menu.read(cx).focus_handle.clone());
    assert!(
        cx.update(|window, _| button_focus.is_focused(window)),
        "the keyboard is on the + button"
    );
}
