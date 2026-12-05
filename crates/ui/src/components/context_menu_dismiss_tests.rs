//! A press outside an open [`ContextMenu`] backs out of it like Escape: the menu tells
//! its owner [`ContextMenuEvent::Dismissed`], so every dropdown and right-click menu
//! built on it closes when the user clicks elsewhere. An owner that watches outside
//! presses itself opts out, so one press never dismisses twice.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, IntoElement, Modifiers, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, point, px,
};

use crate::components::context_menu::{ContextMenu, ContextMenuEvent, floating_menu};
use crate::test_support::{draw_window, init_test};
use crate::units::px_to_rems;

/// The height of the probe's trigger slot, in pixels at the default scale.
const TRIGGER_HEIGHT_PX: f32 = 24.;

struct Probe {
    menu: Entity<ContextMenu>,
}

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                div()
                    .relative()
                    .h(px_to_rems(TRIGGER_HEIGHT_PX))
                    .children(floating_menu(
                        &Some(self.menu.clone()),
                        px_to_rems(TRIGGER_HEIGHT_PX),
                        cx,
                    )),
            )
    }
}

/// A window with an open, focused menu, and a counter of the `Dismissed` events it
/// emitted.
fn open_menu(
    cx: &mut TestAppContext,
    owner_handles_outside_press: bool,
) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
    cx.update(init_test);
    let dismissed = Rc::new(Cell::new(0));
    let counter = dismissed.clone();
    let (_probe, cx) = cx.add_window_view(move |window, cx| {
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
        Probe { menu }
    });
    draw_window(cx);
    (dismissed, cx)
}

#[gpui::test]
fn test_context_menu_dismisses_on_click_outside(cx: &mut TestAppContext) {
    let (dismissed, cx) = open_menu(cx, false);

    cx.simulate_click(point(px(600.), px(400.)), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(
        dismissed.get(),
        1,
        "a press outside the menu dismisses it once"
    );
}

#[gpui::test]
fn test_context_menu_click_on_an_entry_is_not_an_outside_press(cx: &mut TestAppContext) {
    let (dismissed, cx) = open_menu(cx, false);
    let entry = cx.debug_bounds("Open").expect("the entry is on screen");

    cx.simulate_click(entry.center(), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(
        dismissed.get(),
        1,
        "running the entry dismisses once, not twice"
    );
}

#[gpui::test]
fn test_context_menu_dismisses_on_escape(cx: &mut TestAppContext) {
    let (dismissed, cx) = open_menu(cx, false);

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    assert_eq!(dismissed.get(), 1, "Escape dismisses the menu");
}

#[gpui::test]
fn test_context_menu_leaves_outside_presses_to_an_owner_that_handles_them(cx: &mut TestAppContext) {
    let (dismissed, cx) = open_menu(cx, true);

    cx.simulate_click(point(px(600.), px(400.)), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(
        dismissed.get(),
        0,
        "the owner closes it on its own outside-press watch"
    );
}
