//! The status bar pill: hidden while up to date, "Update available · v…" when a release
//! is offered, and gone after Skip this version until a newer release appears.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, Transport};
use settings::SettingsStore;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::*;
use crate::update_scheduler::{CHECK_INTERVAL, FIRST_CHECK_DELAY};

fn release_json(tag: &str) -> String {
    format!(
        r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"html_url":"https://github.com/mhosseinab/pustman/releases/tag/{tag}","body":"- Notes for {tag}","published_at":"2026-12-10T00:00:00Z"}}"#
    )
}

fn workspace_with_pill<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
) -> (
    Entity<UpdatePill>,
    tempfile::TempDir,
    &'a mut VisualTestContext,
) {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let settings_file = dir.path().join("settings.json");
    let transport: Arc<dyn Transport> = Arc::new(transport.clone());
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
    (pill, dir, cx)
}

fn first_check(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(FIRST_CHECK_DELAY);
    cx.run_until_parked();
}

fn pill_label(pill: &Entity<UpdatePill>, cx: &mut VisualTestContext) -> Option<String> {
    cx.read(|cx| pill.read(cx).label(cx).map(|label| label.to_string()))
}

fn pill_drawn(cx: &mut VisualTestContext) -> bool {
    draw_window(cx);
    cx.debug_bounds(UPDATE_PILL_SELECTOR).is_some()
}

#[gpui::test]
fn pill_hidden_when_up_to_date(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, "[]");
    let (pill, _dir, cx) = workspace_with_pill(cx, &transport);

    first_check(cx);

    assert_eq!(transport.requests().len(), 1);
    assert_eq!(pill_label(&pill, cx), None);
    assert!(!pill_drawn(cx), "no pill while up to date");
}

#[gpui::test]
fn pill_shows_available_version(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(
        Duration::ZERO,
        200,
        format!("[{}]", release_json("v99.0.0")),
    );
    let (pill, _dir, cx) = workspace_with_pill(cx, &transport);

    first_check(cx);

    assert_eq!(
        pill_label(&pill, cx).as_deref(),
        Some("Update available · v99.0.0")
    );
    assert!(pill_drawn(cx), "the pill renders in the status bar");

    cx.update(|window, cx| pill.update(cx, |pill, cx| pill.set_open(true, window, cx)));
    draw_window(cx);
    assert!(
        cx.debug_bounds(RELEASE_POPOVER_SELECTOR).is_some(),
        "opening the pill shows the release popover"
    );
    cx.simulate_keystrokes("escape");
    draw_window(cx);
    assert!(
        cx.debug_bounds(RELEASE_POPOVER_SELECTOR).is_none(),
        "Esc closes the popover"
    );
}

#[gpui::test]
fn skip_hides_pill_until_newer(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(
        Duration::ZERO,
        200,
        format!("[{}]", release_json("v99.0.0")),
    );
    let (pill, dir, cx) = workspace_with_pill(cx, &transport);
    first_check(cx);
    assert!(pill_label(&pill, cx).is_some());

    cx.update(|window, cx| pill.update(cx, |pill, cx| pill.skip(window, cx)));
    cx.run_until_parked();
    assert_eq!(pill_label(&pill, cx), None, "Skip hides the pill");
    let saved = std::fs::read_to_string(dir.path().join("settings.json")).unwrap_or_default();
    assert!(
        saved.contains(r#""skipped_version": "99.0.0""#),
        "the skip is saved as updates.skipped_version: {saved}"
    );

    transport.push_response(
        Duration::ZERO,
        200,
        format!("[{}]", release_json("v99.0.0")),
    );
    cx.executor().advance_clock(CHECK_INTERVAL);
    cx.run_until_parked();
    assert_eq!(
        pill_label(&pill, cx),
        None,
        "the skipped version stays hidden"
    );

    transport.push_response(
        Duration::ZERO,
        200,
        format!("[{},{}]", release_json("v99.1.0"), release_json("v99.0.0")),
    );
    cx.executor().advance_clock(CHECK_INTERVAL);
    cx.run_until_parked();
    assert_eq!(
        pill_label(&pill, cx).as_deref(),
        Some("Update available · v99.1.0"),
        "a newer release shows the pill again"
    );
}
