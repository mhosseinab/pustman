//! The Console's Clear asks first, at the Clear button that asked: the confirm
//! floats right under that button, Cancel takes focus, Escape and a click outside keep
//! every entry, and only the destructive answer empties the console.

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px, size};
use pustman_actions::console::Clear;
use ui::components::confirm_popover::CONFIRM_POPOVER_SELECTOR;
use ui::test_support::{draw_window, init_test};

use super::{CLEAR_CONTROL, ConsolePanel};
use crate::{ConsoleEntry, ConsoleLevel, ConsoleStore};

fn entry(url: &str) -> ConsoleEntry {
    ConsoleEntry {
        level: ConsoleLevel::Info,
        protocol: "http".to_string(),
        method: Some(api_model::Method::Get),
        url: url.to_string(),
        status: Some(200),
        time: Some(std::time::Duration::from_millis(12)),
        size: Some(34),
        raw_request: format!("GET {url}"),
        raw_response: "200 OK".to_string(),
    }
}

/// A panel with two entries whose Clear confirm is up.
fn asking_panel(cx: &mut TestAppContext) -> (Entity<ConsolePanel>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (panel, cx) = cx.add_window_view(ConsolePanel::new);
    cx.simulate_resize(size(px(1000.), px(600.)));
    cx.update(|window, cx| {
        ConsoleStore::push(cx, entry("https://api.test/one"));
        ConsoleStore::push(cx, entry("https://api.test/two"));
        let handle = panel.read(cx).focus_handle.clone();
        window.focus(&handle, cx);
    });
    draw_window(cx);
    cx.dispatch_action(Clear);
    draw_window(cx);
    assert!(cx.read(|cx| panel.read(cx).is_confirming_clear()));
    assert_eq!(
        cx.read(|cx| cx.global::<ConsoleStore>().len()),
        2,
        "nothing is gone until the confirm is answered"
    );
    (panel, cx)
}

#[gpui::test]
fn test_console_clear_confirm_floats_at_the_clear_button(cx: &mut TestAppContext) {
    let (_panel, cx) = asking_panel(cx);
    let button = cx.debug_bounds(CLEAR_CONTROL).expect("Clear is drawn");
    let confirm = cx
        .debug_bounds(CONFIRM_POPOVER_SELECTOR)
        .expect("the confirm is drawn");
    let gap = confirm.top() - button.bottom();
    assert!(
        gap >= px(0.) && gap <= px(8.),
        "confirm {confirm:?} sits right under Clear {button:?}"
    );
    assert!(
        (confirm.right() - button.right()).abs() <= px(8.),
        "confirm {confirm:?} lines up with Clear's trailing edge {button:?}"
    );
}

#[gpui::test]
fn test_console_clear_confirm_focuses_cancel_and_escape_keeps_entries(cx: &mut TestAppContext) {
    let (panel, cx) = asking_panel(cx);
    let cancel_focused =
        cx.update(|window, cx| panel.read(cx).cancel_clear_focus.is_focused(window));
    assert!(cancel_focused, "Cancel is the safe default focus");
    cx.simulate_keystrokes("escape");
    draw_window(cx);
    assert!(!cx.read(|cx| panel.read(cx).is_confirming_clear()));
    assert_eq!(cx.read(|cx| cx.global::<ConsoleStore>().len()), 2);
    let clear_focused = cx.update(|window, cx| panel.read(cx).clear_focus.is_focused(window));
    assert!(clear_focused, "focus returns to the Clear button");
}

#[gpui::test]
fn test_console_clear_confirm_click_outside_keeps_entries(cx: &mut TestAppContext) {
    let (panel, cx) = asking_panel(cx);
    cx.simulate_click(point(px(20.), px(500.)), Modifiers::none());
    draw_window(cx);
    assert!(!cx.read(|cx| panel.read(cx).is_confirming_clear()));
    assert_eq!(cx.read(|cx| cx.global::<ConsoleStore>().len()), 2);
}
