//! Closing a toast by hand runs the dismiss handler its caller gave it as well as taking
//! it off the stack: pushing it must not throw the caller's handler away.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Modifiers, TestAppContext};

use crate::components::toast::{Toast, Toasts, toast_dismiss_selector};
use crate::test_support::{draw_window, init_test};

#[gpui::test]
fn closing_a_pushed_toast_runs_the_callers_dismiss_handler_and_removes_it(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (toasts, cx) = cx.add_window_view(|_, cx| Toasts::new(cx));
    let closed = Rc::new(Cell::new(0));

    toasts.update(cx, |toasts, cx| {
        let closed = closed.clone();
        toasts.push(
            Toast::new("failed", "Request failed")
                .on_dismiss(move |_, _, _| closed.set(closed.get() + 1)),
            None,
            cx,
        );
    });
    draw_window(cx);

    let close = cx
        .debug_bounds(Box::leak(
            toast_dismiss_selector("Request failed").into_boxed_str(),
        ))
        .expect("the toast's close button is on screen");
    cx.simulate_click(close.center(), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(closed.get(), 1, "the caller's handler ran exactly once");
    assert_eq!(
        cx.read(|cx| toasts.read(cx).len()),
        0,
        "the toast left the stack"
    );
}

#[gpui::test]
fn closing_a_pushed_toast_without_a_handler_still_removes_it(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (toasts, cx) = cx.add_window_view(|_, cx| Toasts::new(cx));

    toasts.update(cx, |toasts, cx| {
        toasts.push(Toast::new("saved", "Saved"), None, cx);
    });
    draw_window(cx);

    let close = cx
        .debug_bounds(Box::leak(toast_dismiss_selector("Saved").into_boxed_str()))
        .expect("the toast's close button is on screen");
    cx.simulate_click(close.center(), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(cx.read(|cx| toasts.read(cx).len()), 0);
}
