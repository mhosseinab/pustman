//! The schedule and the manual check: the first background check waits 30 s, a
//! background failure stays silent, `updates.check = false` sends nothing, and Help ›
//! Check for Updates always ends in a toast. Fake transport and GPUI timers only.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, TransportError};
use settings::SettingsStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::*;

fn workspace_window<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    user_settings: Option<&str>,
) -> (
    Entity<Workspace>,
    tempfile::TempDir,
    &'a mut VisualTestContext,
) {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let settings_file = dir.path().join("settings.json");
    let transport: Arc<dyn Transport> = Arc::new(transport.clone());
    cx.update(|cx| {
        init_test(cx);
        workspace::init(cx);
        if let Err(error) = SettingsStore::reload(cx, user_settings) {
            panic!("test settings must parse: {error}");
        }
        crate::init(transport, settings_file, cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    (workspace, dir, cx)
}

fn toast_shown(cx: &mut VisualTestContext, message: &str) -> bool {
    draw_window(cx);
    let selector: &'static str = toast_message_selector(message).leak();
    cx.debug_bounds(selector).is_some()
}

fn toasts_len(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| workspace.read_with(cx, |workspace, cx| workspace.toasts().read(cx).len()))
}

fn run_manual_check(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    let weak = workspace.downgrade();
    cx.update(|_, cx| check_for_updates(weak, cx));
    cx.run_until_parked();
}

#[gpui::test]
fn manual_check_toasts_up_to_date(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, "[]");
    let (workspace, _dir, cx) = workspace_window(cx, &transport, None);

    run_manual_check(&workspace, cx);

    assert_eq!(transport.requests().len(), 1);
    assert!(
        toast_shown(
            cx,
            &format!("You're up to date (v{})", crate::CURRENT_VERSION)
        ),
        "the manual check reports that the app is up to date"
    );
}

#[gpui::test]
fn manual_check_toasts_error(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_error(
        Duration::ZERO,
        TransportError::Io {
            detail: "connection refused".into(),
        },
    );
    let (workspace, _dir, cx) = workspace_window(cx, &transport, None);

    run_manual_check(&workspace, cx);

    assert!(
        toast_shown(
            cx,
            "Couldn't check for updates: GitHub could not be reached"
        ),
        "a failed manual check reaches the user as a toast"
    );
}

#[gpui::test]
fn background_error_is_silent(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 500, "oops");
    let (workspace, _dir, cx) = workspace_window(cx, &transport, None);

    cx.executor()
        .advance_clock(FIRST_CHECK_DELAY - Duration::from_secs(1));
    cx.run_until_parked();
    assert!(
        transport.requests().is_empty(),
        "nothing is sent before the first 30 s"
    );

    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(transport.requests().len(), 1, "the first check ran at 30 s");
    assert_eq!(
        toasts_len(&workspace, cx),
        0,
        "a background failure shows no toast"
    );
    let checker = cx.update(|_, cx| UpdateChecker::global(cx));
    let available = checker.map(|checker| cx.read(|cx| checker.read(cx).available().cloned()));
    assert_eq!(available, Some(None), "and no pill");

    transport.push_response(Duration::ZERO, 200, "[]");
    cx.executor().advance_clock(CHECK_INTERVAL);
    cx.run_until_parked();
    assert_eq!(
        transport.requests().len(),
        2,
        "the next check runs 24 h later"
    );
}

#[gpui::test]
fn disabled_setting_makes_no_request(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let (_workspace, _dir, cx) =
        workspace_window(cx, &transport, Some(r#"{"updates": {"check": false}}"#));

    cx.executor()
        .advance_clock(FIRST_CHECK_DELAY + CHECK_INTERVAL * 3);
    cx.run_until_parked();

    assert!(
        transport.requests().is_empty(),
        "updates.check = false sends no request"
    );
}
