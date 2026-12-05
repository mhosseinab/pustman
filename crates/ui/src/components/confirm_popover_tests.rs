//! The shared destructive confirm floats at the button that asked, Cancel takes focus,
//! and Escape or a press outside cancels without confirming.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Context, ElementId, FocusHandle, InteractiveElement, IntoElement, Modifiers, ParentElement,
    Render, SharedString, Styled, TestAppContext, VisualTestContext, Window, div, point, px, size,
};

use super::{CONFIRM_POPOVER_SELECTOR, ConfirmPopover};
use crate::h_flex;
use crate::test_support::{draw_window, init_test};
use crate::units::px_to_rems;

const TRIGGER: &str = "confirm-trigger";

struct Probe {
    open: bool,
    cancel_focus: FocusHandle,
    confirmed: Rc<Cell<u32>>,
}

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let weak_cancel = weak.clone();
        let confirmed = self.confirmed.clone();
        let popover = self.open.then(|| {
            ConfirmPopover::new(
                ElementId::Name(SharedString::new_static("probe-confirm")),
                "Clear all 8 messages? This cannot be undone.",
                "Clear",
                self.cancel_focus.clone(),
                move |_, cx| {
                    confirmed.set(confirmed.get() + 1);
                    weak.update(cx, |probe, cx| {
                        probe.open = false;
                        cx.notify();
                    })
                    .ok();
                },
                move |_, cx| {
                    weak_cancel
                        .update(cx, |probe, cx| {
                            probe.open = false;
                            cx.notify();
                        })
                        .ok();
                },
            )
            .anchor(cx)
        });
        h_flex().size_full().justify_end().items_start().child(
            div()
                .relative()
                .child(
                    div()
                        .id(ElementId::Name(SharedString::new_static(TRIGGER)))
                        .debug_selector(|| TRIGGER.to_owned())
                        .w(px_to_rems(60.))
                        .h(px_to_rems(28.)),
                )
                .children(popover),
        )
    }
}

fn open_probe(
    cx: &mut TestAppContext,
) -> (gpui::Entity<Probe>, &mut VisualTestContext, Rc<Cell<u32>>) {
    cx.update(init_test);
    let confirmed = Rc::new(Cell::new(0));
    let counter = confirmed.clone();
    let (probe, cx) = cx.add_window_view(move |window, cx| {
        let cancel_focus = cx.focus_handle();
        window.focus(&cancel_focus, cx);
        Probe {
            open: true,
            cancel_focus,
            confirmed: counter,
        }
    });
    cx.simulate_resize(size(px(800.), px(400.)));
    draw_window(cx);
    (probe, cx, confirmed)
}

#[gpui::test]
fn test_confirm_floats_directly_under_its_trigger_right_aligned(cx: &mut TestAppContext) {
    let (_probe, cx, _) = open_probe(cx);
    let trigger = cx.debug_bounds(TRIGGER).expect("trigger drawn");
    let popover = cx
        .debug_bounds(CONFIRM_POPOVER_SELECTOR)
        .expect("popover drawn");
    let gap = popover.top() - trigger.bottom();
    assert!(
        gap >= px(0.) && gap <= px(8.),
        "popover top {popover:?} must sit just under trigger {trigger:?}"
    );
    assert!(
        (popover.right() - trigger.right()).abs() <= px(8.),
        "popover {popover:?} must line up with the trigger's trailing edge {trigger:?}"
    );
}

#[gpui::test]
fn test_cancel_holds_focus_when_the_confirm_opens(cx: &mut TestAppContext) {
    let (probe, cx, _) = open_probe(cx);
    let focused = cx.update(|window, cx| probe.read(cx).cancel_focus.is_focused(window));
    assert!(focused, "Cancel is the safe default focus");
}

#[gpui::test]
fn test_escape_cancels_without_confirming(cx: &mut TestAppContext) {
    let (probe, cx, confirmed) = open_probe(cx);
    cx.simulate_keystrokes("escape");
    draw_window(cx);
    assert!(!cx.read(|cx| probe.read(cx).open));
    assert_eq!(confirmed.get(), 0);
}

#[gpui::test]
fn test_enter_on_cancel_does_not_confirm(cx: &mut TestAppContext) {
    let (_probe, cx, confirmed) = open_probe(cx);
    cx.simulate_keystrokes("enter");
    draw_window(cx);
    assert_eq!(confirmed.get(), 0);
}

#[gpui::test]
fn test_click_outside_cancels_without_confirming(cx: &mut TestAppContext) {
    let (probe, cx, confirmed) = open_probe(cx);
    cx.simulate_click(point(px(20.), px(300.)), Modifiers::none());
    draw_window(cx);
    assert!(!cx.read(|cx| probe.read(cx).open));
    assert_eq!(confirmed.get(), 0);
}
