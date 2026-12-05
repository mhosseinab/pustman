use std::time::Duration;

use gpui::TestAppContext;
use http_engine::FakeTransport;
use semver::Version;
use settings::UpdateChannel;

use super::*;

fn stable() -> UpdateSettings {
    UpdateSettings {
        check: true,
        channel: UpdateChannel::Stable,
        skipped_version: None,
    }
}

async fn offered_url(cx: &TestAppContext, html_url: &str) -> Option<String> {
    let body = serde_json::json!([{
        "tag_name": "v1.2.0",
        "html_url": html_url,
        "body": "Notes",
    }])
    .to_string();
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, body);
    let current = Version::new(1, 0, 0);
    let (result, _) = check(&transport, &UpdateState::default(), &current, &stable(), 1).await;
    match result {
        CheckResult::Available(release) => Some(release.html_url),
        _ => None,
    }
}

#[gpui::test]
async fn untrusted_release_urls_are_replaced_by_the_tag_page(cx: &mut TestAppContext) {
    let fallback = "https://github.com/mhosseinab/pustman/releases/tag/v1.2.0";
    for hostile in [
        "https://evil.example/mhosseinab/pustman/releases/tag/v1.2.0",
        "javascript:alert(1)",
        "http://github.com/mhosseinab/pustman/releases/tag/v1.2.0",
        "",
        "https://github.com.evil.example/mhosseinab/pustman/releases/",
        "https://github.com/someone/else/releases/tag/v1.2.0",
    ] {
        assert_eq!(
            offered_url(cx, hostile).await.as_deref(),
            Some(fallback),
            "{hostile}"
        );
    }
}

#[gpui::test]
async fn a_trusted_release_url_is_kept(cx: &mut TestAppContext) {
    let url = "https://github.com/mhosseinab/pustman/releases/tag/v1.2.0";
    assert_eq!(offered_url(cx, url).await.as_deref(), Some(url));
}

#[test]
fn notes_drop_format_and_bidi_controls_and_stay_capped() {
    let notes = plain_notes("a\u{200B}b\u{202E}c\u{2066}d\u{FEFF}e\u{200F}\n\tf");
    assert_eq!(notes, "abcde\n\tf");
    let capped = plain_notes(&"x\u{200B}".repeat(NOTES_LIMIT));
    assert_eq!(capped.len(), NOTES_LIMIT);
    assert!(capped.chars().all(|character| character == 'x'));
}

#[test]
fn etags_that_are_long_or_not_visible_ascii_are_dropped() {
    assert!(valid_etag("W/\"abc123\""));
    assert!(valid_etag(&"a".repeat(ETAG_LIMIT)));
    assert!(!valid_etag(""));
    assert!(!valid_etag(&"a".repeat(ETAG_LIMIT + 1)));
    assert!(!valid_etag("\"a b\""));
    assert!(!valid_etag("\"a\r\nX: y\""));
    assert!(!valid_etag("\"\u{e9}\""));
}

/// One check under `first` (200), then one under `second` answered with a 304.
async fn first_then_not_modified(
    cx: &TestAppContext,
    first: &UpdateSettings,
    second: &UpdateSettings,
) -> (CheckResult, CheckResult) {
    let body = serde_json::json!([
        {"tag_name": "v1.2.0-beta.1", "prerelease": true},
        {"tag_name": "v1.1.0"},
    ])
    .to_string();
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, body);
    transport.push_response(Duration::ZERO, 304, String::new());
    let current = Version::new(1, 0, 0);
    let (before, state) = check(&transport, &UpdateState::default(), &current, first, 1).await;
    let (after, _) = check(&transport, &state, &current, second, 2).await;
    (before, after)
}

fn offered(result: &CheckResult) -> Option<String> {
    match result {
        CheckResult::Available(release) => Some(release.version.to_string()),
        _ => None,
    }
}

#[gpui::test]
async fn switching_to_beta_under_not_modified_offers_the_beta(cx: &mut TestAppContext) {
    let beta = UpdateSettings {
        channel: UpdateChannel::Beta,
        ..stable()
    };
    let (before, after) = first_then_not_modified(cx, &stable(), &beta).await;
    assert_eq!(offered(&before).as_deref(), Some("1.1.0"));
    assert_eq!(offered(&after).as_deref(), Some("1.2.0-beta.1"));
}

#[gpui::test]
async fn unskipping_under_not_modified_offers_the_version_again(cx: &mut TestAppContext) {
    let skipping = UpdateSettings {
        skipped_version: Some(Version::new(1, 1, 0)),
        ..stable()
    };
    let (before, after) = first_then_not_modified(cx, &skipping, &stable()).await;
    assert_eq!(before, CheckResult::UpToDate);
    assert_eq!(offered(&after).as_deref(), Some("1.1.0"));
}
