//! While no release is offered the pill's status-bar slot is hidden, so it leaves no gap
//! beside the other readouts; once a release is offered the slot is shown.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, Transport};
use settings::SettingsStore;
use ui::test_support::init_test;
use workspace::Workspace;

use super::UpdatePill;
use crate::update_scheduler::FIRST_CHECK_DELAY;

const NEWER_RELEASE: &str = r#"[{"tag_name":"v99.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/mhosseinab/pustman/releases/tag/v99.0.0","body":"- Notes","published_at":"2026-12-10T00:00:00Z"}]"#;

fn workspace_with_pill<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
) -> (
    Entity<Workspace>,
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
    let pill = cx
        .read(|cx| {
            workspace
                .read(cx)
                .status_bar()
                .read(cx)
                .right_items()
                .last()
                .and_then(|item| item.clone().downcast::<UpdatePill>().ok())
        })
        .unwrap_or_else(|| panic!("the pill is the status bar's last right item"));
    (workspace, pill, dir, cx)
}

fn slot_hidden(
    workspace: &Entity<Workspace>,
    pill: &Entity<UpdatePill>,
    cx: &mut VisualTestContext,
) -> bool {
    cx.read(|cx| {
        workspace
            .read(cx)
            .status_bar()
            .read(cx)
            .is_item_hidden(pill.entity_id())
    })
}

#[gpui::test]
fn the_pill_slot_is_hidden_while_up_to_date(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, "[]");
    let (workspace, pill, _dir, cx) = workspace_with_pill(cx, &transport);

    assert!(
        slot_hidden(&workspace, &pill, cx),
        "hidden before any check"
    );
    cx.executor().advance_clock(FIRST_CHECK_DELAY);
    cx.run_until_parked();
    assert!(
        slot_hidden(&workspace, &pill, cx),
        "hidden while up to date"
    );
}

#[gpui::test]
fn the_pill_slot_is_shown_once_a_release_is_offered(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, NEWER_RELEASE);
    let (workspace, pill, _dir, cx) = workspace_with_pill(cx, &transport);

    cx.executor().advance_clock(FIRST_CHECK_DELAY);
    cx.run_until_parked();

    assert!(
        cx.read(|cx| pill.read(cx).label(cx)).is_some(),
        "a release is offered"
    );
    assert!(!slot_hidden(&workspace, &pill, cx), "its slot is shown");
}
