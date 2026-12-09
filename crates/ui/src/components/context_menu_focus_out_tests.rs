//! Keyboard focus leaving an open menu — Tab away, or anything else that moves focus —
//! dismisses it exactly once, like an outside press. A menu whose owner watches outside
//! presses itself leaves focus loss to that owner too.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestAppContext, VisualTestContext, Window, div,
};

use crate::components::context_menu::{ContextMenu, ContextMenuEvent};
use crate::test_support::{draw_window, init_test};

struct Host {
    menu: Entity<ContextMenu>,
    elsewhere: FocusHandle,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().track_focus(&self.elsewhere).child("elsewhere"))
            .child(self.menu.clone())
    }
}

fn open_menu(
    cx: &mut TestAppContext,
    owner_handles_outside_press: bool,
) -> (Entity<Host>, Rc<Cell<usize>>, &mut VisualTestContext) {
    cx.update(init_test);
    let dismissed = Rc::new(Cell::new(0));
    let counter = dismissed.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let menu = cx.new(|cx| {
            let menu = ContextMenu::new(cx).entry("Open", |_, _, _| {});
            if owner_handles_outside_press {
                menu.owner_handles_outside_press()
            } else {
                menu
            }
        });
        cx.subscribe(&menu, move |_, _, event: &ContextMenuEvent, _| {
            if *event == ContextMenuEvent::Dismissed {
                counter.set(counter.get() + 1);
            }
        })
        .detach();
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        Host {
            menu,
            elsewhere: cx.focus_handle(),
        }
    });
    // GPUI reports focus leaving an element only in the active window.
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);
    (host, dismissed, cx)
}

fn move_focus_elsewhere(host: &Entity<Host>, cx: &mut VisualTestContext) {
    let elsewhere = cx.read(|cx| host.read(cx).elsewhere.clone());
    cx.update(|window, cx| window.focus(&elsewhere, cx));
    // Focus listeners compare the focus path of one painted frame with the next.
    draw_window(cx);
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn focus_leaving_the_menu_dismisses_it_once(cx: &mut TestAppContext) {
    let (host, dismissed, cx) = open_menu(cx, false);

    move_focus_elsewhere(&host, cx);

    assert_eq!(dismissed.get(), 1, "losing focus dismissed the menu once");
    let elsewhere = cx.read(|cx| host.read(cx).elsewhere.clone());
    assert!(
        cx.update(|window, _| elsewhere.is_focused(window)),
        "focus stays where it went"
    );
}

#[gpui::test]
fn escape_then_focus_loss_dismisses_only_once(cx: &mut TestAppContext) {
    let (host, dismissed, cx) = open_menu(cx, false);

    crate::test_support::press_key(cx, "escape");
    move_focus_elsewhere(&host, cx);

    assert_eq!(
        dismissed.get(),
        1,
        "the focus loss after Escape said nothing more"
    );
}

#[gpui::test]
fn an_owner_that_handles_outside_presses_also_owns_focus_loss(cx: &mut TestAppContext) {
    let (host, dismissed, cx) = open_menu(cx, true);

    move_focus_elsewhere(&host, cx);

    assert_eq!(
        dismissed.get(),
        0,
        "the menu leaves focus loss to its owner"
    );
}
