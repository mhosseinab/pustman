//! The "New" menu from the keyboard: Down steps over a kind that cannot run yet, and
//! Enter runs the kind the highlight landed on.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Context, Entity, IntoElement, Modifiers, ParentElement, Render, TestAppContext,
    VisualTestContext, Window,
};
use pustman_actions::workspace::{NewRequest, NewWebSocketRequest};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test, press_key};

use crate::new_menu::{NEW_MENU_BUTTON, NewMenu};

struct Host {
    new_menu: Entity<NewMenu>,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.new_menu.clone())
    }
}

fn host_window(cx: &mut TestAppContext) -> (Entity<NewMenu>, &mut VisualTestContext) {
    cx.update(init_test);
    let (host, cx) = cx.add_window_view(|_window, cx| Host {
        new_menu: cx.new(NewMenu::new),
    });
    let new_menu = cx.read(|cx| host.read(cx).new_menu.clone());
    draw_window(cx);
    (new_menu, cx)
}

#[gpui::test]
fn down_skips_a_kind_that_cannot_run_and_enter_runs_the_next_one(cx: &mut TestAppContext) {
    let (new_menu, cx) = host_window(cx);
    let http = Rc::new(Cell::new(0));
    let websocket = Rc::new(Cell::new(0));
    // HTTP and WebSocket have editors; GraphQL, between them, does not.
    cx.update(|_, cx| {
        let http = http.clone();
        cx.on_action(move |_: &NewRequest, _cx| http.set(http.get() + 1));
        let websocket = websocket.clone();
        cx.on_action(move |_: &NewWebSocketRequest, _cx| websocket.set(websocket.get() + 1));
    });

    let button = cx
        .debug_bounds(NEW_MENU_BUTTON)
        .expect("the \"+\" button is on screen");
    cx.simulate_click(button.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.read(|cx| new_menu.read(cx).is_open()),
        "\"+\" opened the menu"
    );

    press_key(cx, "down");
    press_key(cx, "enter");

    assert_eq!(
        websocket.get(),
        1,
        "Down stepped over GraphQL onto WebSocket"
    );
    assert_eq!(http.get(), 0, "HTTP did not run");
    assert!(
        !cx.read(|cx| new_menu.read(cx).is_open()),
        "running an entry closes the menu"
    );
}
