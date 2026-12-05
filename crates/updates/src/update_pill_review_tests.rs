//! Review fixes: a second click on the pill closes the popover, the popover keeps Tab
//! inside and closes on Esc from anywhere in it, and a failed Skip keeps the pill.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, Transport};
use settings::SettingsStore;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::*;
use crate::update_scheduler::FIRST_CHECK_DELAY;

const RELEASE: &str = r#"[{"tag_name":"v99.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/mhosseinab/pustman/releases/tag/v99.0.0","body":"- Notes","published_at":"2026-12-10T00:00:00Z"}]"#;

fn offered_pill(
    cx: &mut TestAppContext,
) -> (
    Entity<UpdatePill>,
    tempfile::TempDir,
    &mut VisualTestContext,
) {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let settings_file = dir.path().join("settings.json");
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, RELEASE);
    let transport: Arc<dyn Transport> = Arc::new(transport);
    cx.update(|cx| {
        init_test(cx);
        workspace::init(cx);
        if let Err(error) = SettingsStore::reload(cx, None) {
            panic!("default settings must parse: {error}");
        }
        crate::init(transport, settings_file, cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let pill = cx.read(|cx| {
        workspace
            .read(cx)
            .status_bar()
            .read(cx)
            .right_items()
            .last()
            .and_then(|item| item.clone().downcast::<UpdatePill>().ok())
    });
    let pill = pill.unwrap_or_else(|| panic!("the pill is the status bar's last right item"));
    cx.executor().advance_clock(FIRST_CHECK_DELAY);
    cx.run_until_parked();
    assert!(cx.read(|cx| pill.read(cx).label(cx).is_some()));
    (pill, dir, cx)
}

fn popover_shown(cx: &mut VisualTestContext) -> bool {
    draw_window(cx);
    cx.debug_bounds(RELEASE_POPOVER_SELECTOR).is_some()
}

#[gpui::test]
fn test_clicking_the_pill_again_closes_the_popover(cx: &mut TestAppContext) {
    let (pill, _dir, cx) = offered_pill(cx);
    draw_window(cx);
    let bounds = cx
        .debug_bounds(UPDATE_PILL_SELECTOR)
        .unwrap_or_else(|| panic!("the pill is drawn"));

    cx.simulate_click(bounds.center(), Modifiers::none());
    assert!(popover_shown(cx), "the first click opens the popover");

    cx.simulate_click(bounds.center(), Modifiers::none());
    assert!(!popover_shown(cx), "the second click closes it");
    assert!(cx.read(|cx| !pill.read(cx).is_open()));
}

#[gpui::test]
fn test_esc_closes_the_popover_after_tabbing_inside_it(cx: &mut TestAppContext) {
    let (pill, _dir, cx) = offered_pill(cx);
    cx.update(|window, cx| pill.update(cx, |pill, cx| pill.set_open(true, window, cx)));
    assert!(popover_shown(cx));

    // Download → (wraps) notes → Skip: focus never leaves the popover.
    cx.simulate_keystrokes("tab");
    draw_window(cx);
    let notes_focused = cx.update(|window, cx| pill.read(cx).notes_focus.is_focused(window));
    assert!(notes_focused, "Tab from Download wraps to the notes");
    cx.simulate_keystrokes("tab");
    draw_window(cx);
    let skip_focused = cx.update(|window, cx| pill.read(cx).skip_focus.is_focused(window));
    assert!(skip_focused, "Tab from the notes reaches Skip");

    cx.simulate_keystrokes("escape");
    assert!(!popover_shown(cx), "Esc closes the popover");
    let pill_focused = cx.update(|window, cx| pill.read(cx).pill_focus.is_focused(window));
    assert!(pill_focused, "focus returns to the pill");
}

#[gpui::test]
fn test_failed_skip_keeps_the_pill(cx: &mut TestAppContext) {
    let (pill, dir, cx) = offered_pill(cx);
    std::fs::write(dir.path().join("settings.json"), "not json")
        .unwrap_or_else(|error| panic!("{error}"));

    cx.update(|window, cx| pill.update(cx, |pill, cx| pill.skip(window, cx)));
    cx.run_until_parked();

    assert_eq!(
        cx.read(|cx| pill.read(cx).label(cx).map(|label| label.to_string())),
        Some("Update available · v99.0.0".to_string()),
        "a skip that was not saved keeps the offer"
    );
}
