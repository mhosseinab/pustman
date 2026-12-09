//! Download in the update popover opens the Pustman download page, not the release
//! page GitHub reports.

use std::sync::Arc;
use std::time::Duration;

use gpui::TestAppContext;
use http_engine::{FakeTransport, Transport};
use settings::SettingsStore;
use ui::test_support::init_test;
use workspace::Workspace;

use super::*;
use crate::DOWNLOAD_PAGE_URL;
use crate::update_scheduler::FIRST_CHECK_DELAY;

const NEWER_RELEASE: &str = r#"[{"tag_name":"v99.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/mhosseinab/pustman/releases/tag/v99.0.0","body":"- Notes","published_at":"2026-12-10T00:00:00Z"}]"#;

#[gpui::test]
fn test_download_opens_exactly_the_download_page(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, NEWER_RELEASE);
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
    cx.executor().advance_clock(FIRST_CHECK_DELAY);
    cx.run_until_parked();

    cx.update(|window, cx| {
        pill.update(cx, |pill, cx| {
            pill.set_open(true, window, cx);
            pill.download(window, cx);
        })
    });
    cx.run_until_parked();

    assert_eq!(cx.opened_url().as_deref(), Some(DOWNLOAD_PAGE_URL));
}
