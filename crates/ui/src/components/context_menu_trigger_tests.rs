//! A click on the trigger of an open menu closes it and leaves it closed: the menu
//! dismisses itself only after the click's release has run, so an owner whose trigger
//! opens the menu only while none is open never reopens the one that press closed.

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, Modifiers, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, TestAppContext, VisualTestContext, Window,
    div,
};

use crate::components::context_menu::{ContextMenu, ContextMenuEvent, floating_menu};
use crate::test_support::{draw_window, init_test};
use crate::units::px_to_rems;

const TRIGGER: &str = "menu-trigger";
const TRIGGER_HEIGHT_PX: f32 = 24.;

/// The shape every dropdown owner has: the trigger opens the menu when none is open,
/// and `Dismissed` drops it.
struct Owner {
    menu: Option<Entity<ContextMenu>>,
    _subscription: Option<Subscription>,
}

impl Owner {
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            return;
        }
        let menu = cx.new(|cx| ContextMenu::new(cx).entry("Open", |_, _, _| {}));
        self._subscription = Some(cx.subscribe_in(
            &menu,
            window,
            |owner, _, event: &ContextMenuEvent, _, cx| {
                if *event == ContextMenuEvent::Dismissed {
                    owner.menu = None;
                    cx.notify();
                }
            },
        ));
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.menu = Some(menu);
        cx.notify();
    }
}

impl Render for Owner {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .relative()
                .child(
                    div()
                        .id(TRIGGER)
                        .debug_selector(|| TRIGGER.to_owned())
                        .w(px_to_rems(120.))
                        .h(px_to_rems(TRIGGER_HEIGHT_PX))
                        .on_click(cx.listener(|owner, _, window, cx| owner.open(window, cx))),
                )
                .children(floating_menu(&self.menu, px_to_rems(TRIGGER_HEIGHT_PX), cx)),
        )
    }
}

fn click_trigger(cx: &mut VisualTestContext) {
    let Some(trigger) = cx.debug_bounds(TRIGGER) else {
        panic!("the trigger is on screen");
    };
    cx.simulate_click(trigger.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_clicking_the_trigger_of_an_open_menu_closes_it(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (owner, cx) = cx.add_window_view(|_, _| Owner {
        menu: None,
        _subscription: None,
    });
    draw_window(cx);

    click_trigger(cx);
    assert!(
        cx.read(|cx| owner.read(cx).menu.is_some()),
        "the trigger opens the menu"
    );

    click_trigger(cx);
    assert!(
        cx.read(|cx| owner.read(cx).menu.is_none()),
        "a click on the trigger of the open menu closes it and leaves it closed"
    );
}
