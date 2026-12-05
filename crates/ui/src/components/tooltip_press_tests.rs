//! A press dismisses the pressed control's tooltip: the balloon must not stay drawn
//! over what the click just changed, and it comes back once the pointer has left.

use std::time::Duration;

use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Pixels, Point, Render,
    Styled, TestAppContext, VisualTestContext, Window, div, point, px,
};

use crate::components::behavior::Clickable;
use crate::components::button::{Button, IconButton};
use crate::components::tooltip::{TOOLTIP_SELECTOR, Tooltip};
use crate::icons::IconName;
use crate::test_support::{draw_window, init_test};

/// Longer than GPUI's tooltip show delay (500 ms).
const PAST_TOOLTIP_DELAY: Duration = Duration::from_millis(600);

const HOST_SELECTOR: &str = "press-host";

struct SendButton {
    icon_only: bool,
}

impl Render for SendButton {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let tooltip = Tooltip::with_meta("Send", "Send the message on the open session");
        div().size_full().p(px(40.)).child(
            div()
                .debug_selector(|| HOST_SELECTOR.into())
                .w(px(120.))
                .child(if self.icon_only {
                    IconButton::new("send", IconName::Send, tooltip)
                        .on_click(|_, _, _| {})
                        .into_any_element()
                } else {
                    Button::new("send", "Send")
                        .tooltip(tooltip)
                        .on_click(|_, _, _| {})
                        .into_any_element()
                }),
        )
    }
}

fn hover(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_mouse_move(position, None, Modifiers::none());
    draw_window(cx);
    cx.executor().advance_clock(PAST_TOOLTIP_DELAY);
    cx.run_until_parked();
    draw_window(cx);
}

fn tooltip_shown(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(TOOLTIP_SELECTOR).is_some()
}

fn assert_press_hides_tooltip_until_pointer_leaves(icon_only: bool, cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| SendButton { icon_only });
    draw_window(cx);
    let host = cx.debug_bounds(HOST_SELECTOR).expect("the button rendered");
    let target = point(host.left() + px(6.), host.top() + px(6.));

    hover(cx, target);
    assert!(tooltip_shown(cx), "hovering the button shows its tooltip");

    // The pointer drifts into the tooltip's transparent clearance band before clicking:
    // exactly where GPUI's own mouse-down dismissal does not fire.
    let pressed_at = target + point(px(3.), px(3.));
    cx.simulate_mouse_move(pressed_at, None, Modifiers::none());
    draw_window(cx);
    cx.simulate_click(pressed_at, Modifiers::none());
    draw_window(cx);
    cx.executor().advance_clock(PAST_TOOLTIP_DELAY);
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        !tooltip_shown(cx),
        "the tooltip stayed on screen after the click"
    );

    hover(cx, point(px(2.), px(2.)));
    assert!(
        !tooltip_shown(cx),
        "the tooltip showed away from the button"
    );
    hover(cx, target);
    assert!(
        tooltip_shown(cx),
        "the tooltip came back once the pointer re-entered"
    );
}

#[gpui::test]
fn test_clicking_an_icon_button_hides_its_tooltip_until_the_pointer_leaves(
    cx: &mut TestAppContext,
) {
    assert_press_hides_tooltip_until_pointer_leaves(true, cx);
}

#[gpui::test]
fn test_clicking_a_button_hides_its_tooltip_until_the_pointer_leaves(cx: &mut TestAppContext) {
    assert_press_hides_tooltip_until_pointer_leaves(false, cx);
}
