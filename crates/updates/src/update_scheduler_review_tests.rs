//! Review fixes: Skip keeps a symlinked settings file a symlink, and a cached offer is
//! re-validated on load (url, `updates.check`).

use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use http_engine::{FakeTransport, Transport};
use settings::SettingsStore;
use storage::LocalStore;
use ui::test_support::init_test;

use super::*;

fn cached_store(html_url: &str) -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().unwrap_or_else(|error| panic!("store: {error}"));
    store
        .migrate()
        .unwrap_or_else(|error| panic!("migrate: {error}"));
    let release = Release {
        version: semver::Version::new(99, 0, 0),
        html_url: html_url.to_string(),
        notes_markdown: "notes\u{202E}reversed".to_string(),
        published_at: None,
    };
    let state = UpdateState {
        last_checked_at: Some(now_secs()),
        etag: None,
        result: Some(CheckResult::Available(release)),
        candidates: None,
    };
    save_state(&store, &state).unwrap_or_else(|error| panic!("save: {error}"));
    Arc::new(Mutex::new(store))
}

fn checker_with_cache(
    cx: &mut TestAppContext,
    user_settings: Option<&str>,
    html_url: &str,
) -> (Entity<UpdateChecker>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let settings_file = dir.path().join("settings.json");
    let transport: Arc<dyn Transport> = Arc::new(FakeTransport::new(cx.executor()));
    let store = cached_store(html_url);
    let checker = cx.update(|cx| {
        init_test(cx);
        workspace::init(cx);
        if let Err(error) = SettingsStore::reload(cx, user_settings) {
            panic!("test settings must parse: {error}");
        }
        let checker = crate::init(transport, settings_file, cx);
        checker.update(cx, |checker, cx| checker.attach_store(store, cx));
        checker
    });
    cx.run_until_parked();
    (checker, dir)
}

#[gpui::test]
fn test_cached_file_url_is_replaced_by_the_github_release_page(cx: &mut TestAppContext) {
    let (checker, _dir) = checker_with_cache(cx, None, "file:///etc/passwd");
    let available = cx.read(|cx| checker.read(cx).available().cloned());
    let release = available.unwrap_or_else(|| panic!("the cached offer still shows"));
    assert_eq!(
        release.html_url,
        "https://github.com/mhosseinab/pustman/releases/tag/v99.0.0"
    );
    assert_eq!(release.notes_markdown, "notesreversed");
}

#[gpui::test]
fn test_cached_offer_is_hidden_when_update_checks_are_off(cx: &mut TestAppContext) {
    let (checker, _dir) = checker_with_cache(
        cx,
        Some(r#"{"updates":{"check":false}}"#),
        "https://github.com/mhosseinab/pustman/releases/tag/v99.0.0",
    );
    assert!(cx.read(|cx| checker.read(cx).available().is_none()));
}

#[cfg(unix)]
#[test]
fn test_skip_keeps_a_symlinked_settings_file_a_symlink() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let dotfiles = dir.path().join("dotfiles");
    std::fs::create_dir(&dotfiles).unwrap_or_else(|error| panic!("mkdir: {error}"));
    let target = dotfiles.join("settings.json");
    std::fs::write(&target, r#"{"theme":"dark"}"#).unwrap_or_else(|error| panic!("{error}"));
    let link = dir.path().join("settings.json");
    std::os::unix::fs::symlink(&target, &link).unwrap_or_else(|error| panic!("{error}"));

    write_skipped_version(&link, "99.0.0").unwrap_or_else(|error| panic!("skip: {error:#}"));

    let metadata = std::fs::symlink_metadata(&link).unwrap_or_else(|error| panic!("{error}"));
    assert!(
        metadata.file_type().is_symlink(),
        "settings.json stays a symlink"
    );
    let text = std::fs::read_to_string(&target).unwrap_or_default();
    assert!(text.contains(r#""skipped_version": "99.0.0""#), "{text}");
    assert!(text.contains(r#""theme": "dark""#), "{text}");
}

#[test]
fn test_manual_check_names_a_skipped_newer_release() {
    let skipped = semver::Version::new(99, 0, 0);
    let (message, _) = manual_check_message_with_skip(&CheckResult::UpToDate, Some(&skipped));
    assert_eq!(message, "You're up to date (skipped v99.0.0)");
}
