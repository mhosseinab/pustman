//! Two checks in flight at once: the answer of the one started last wins, even when the
//! earlier one is slower and finishes after it.

use std::sync::Arc;
use std::time::Duration;

use gpui::TestAppContext;
use http_engine::{FakeTransport, Transport};
use settings::SettingsStore;
use ui::test_support::init_test;
use workspace::Workspace;

use super::UpdateChecker;

const NEWER_RELEASE: &str = r#"[{"tag_name":"v99.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/mhosseinab/pustman/releases/tag/v99.0.0","body":"- Notes","published_at":"2026-12-10T00:00:00Z"}]"#;

#[gpui::test]
async fn a_slow_earlier_check_does_not_overwrite_a_newer_answer(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    // The first check is slow and finds a release; the second is quick and up to date.
    transport.push_response(Duration::from_secs(10), 200, NEWER_RELEASE);
    transport.push_response(Duration::ZERO, 200, "[]");
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let settings_file = dir.path().join("settings.json");
    let shared: Arc<dyn Transport> = Arc::new(transport.clone());
    cx.update(|cx| {
        init_test(cx);
        workspace::init(cx);
        if let Err(error) = SettingsStore::reload(cx, None) {
            panic!("default settings must parse: {error}");
        }
        crate::init(shared, settings_file, cx);
    });
    let (_workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let checker = cx
        .update(|_, cx| UpdateChecker::global(cx))
        .unwrap_or_else(|| panic!("the checker is installed"));

    let (slow, quick) = checker.update(cx, |checker, cx| {
        (checker.run_check(cx), checker.run_check(cx))
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(11));
    cx.run_until_parked();
    let slow = slow.await;
    let quick = quick.await;

    assert!(
        matches!(slow, super::CheckResult::Available(_)),
        "the slow check still reports what it found to its caller: {slow:?}"
    );
    assert!(matches!(quick, super::CheckResult::UpToDate), "{quick:?}");
    assert!(
        cx.read(|cx| checker.read(cx).available().is_none()),
        "the newer up-to-date answer stands"
    );
}
