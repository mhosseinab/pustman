use std::time::Duration;

use gpui::TestAppContext;
use http_engine::FakeTransport;
use semver::Version;
use settings::UpdateChannel;

use super::*;

fn settings(channel: UpdateChannel, skipped: Option<&str>) -> UpdateSettings {
    UpdateSettings {
        check: true,
        channel,
        skipped_version: skipped.and_then(|text| Version::parse(text).ok()),
    }
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
}

fn release_json(tag: &str, draft: bool, prerelease: bool) -> String {
    format!(
        r#"{{"tag_name":"{tag}","draft":{draft},"prerelease":{prerelease},"html_url":"https://github.com/mhosseinab/pustman/releases/tag/{tag}","body":"Notes for {tag}","published_at":"2026-12-01T00:00:00Z"}}"#
    )
}

fn list(releases: &[String]) -> String {
    format!("[{}]", releases.join(","))
}

async fn run(
    cx: &TestAppContext,
    status: u16,
    body: String,
    state: &UpdateState,
    current: &str,
    settings: &UpdateSettings,
) -> (CheckResult, UpdateState, FakeTransport) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, status, body);
    let (result, next) = check(&transport, state, &version(current), settings, 1_000).await;
    (result, next, transport)
}

fn available_version(result: &CheckResult) -> Option<String> {
    match result {
        CheckResult::Available(release) => Some(release.version.to_string()),
        _ => None,
    }
}

#[gpui::test]
async fn picks_newest_stable_and_ignores_drafts(cx: &mut TestAppContext) {
    let body = list(&[
        release_json("v1.3.0", true, false),
        release_json("v1.2.0", false, false),
        release_json("v1.2.1-beta.1", false, true),
        release_json("v1.1.0", false, false),
    ]);
    let (result, next, _) = run(
        cx,
        200,
        body,
        &UpdateState::default(),
        "1.0.0",
        &settings(UpdateChannel::Stable, None),
    )
    .await;
    assert_eq!(available_version(&result).as_deref(), Some("1.2.0"));
    assert_eq!(next.result, Some(result));
    assert_eq!(next.last_checked_at, Some(1_000));
}

#[gpui::test]
async fn beta_channel_includes_prereleases(cx: &mut TestAppContext) {
    let body = list(&[
        release_json("v1.0.0-beta.5", false, true),
        release_json("v1.0.0-beta.4", false, true),
    ]);
    let (result, _, _) = run(
        cx,
        200,
        body.clone(),
        &UpdateState::default(),
        "1.0.0-beta.4",
        &settings(UpdateChannel::Beta, None),
    )
    .await;
    assert_eq!(available_version(&result).as_deref(), Some("1.0.0-beta.5"));

    let (stable, _, _) = run(
        cx,
        200,
        body,
        &UpdateState::default(),
        "1.0.0-beta.4",
        &settings(UpdateChannel::Stable, None),
    )
    .await;
    assert_eq!(stable, CheckResult::UpToDate);
}

#[gpui::test]
async fn non_semver_tags_are_ignored(cx: &mut TestAppContext) {
    let body = list(&[
        release_json("nightly", false, false),
        release_json("2.0.0", false, false),
        release_json("v2", false, false),
        release_json("v1.1.0", false, false),
    ]);
    let (result, _, _) = run(
        cx,
        200,
        body,
        &UpdateState::default(),
        "1.0.0",
        &settings(UpdateChannel::Stable, None),
    )
    .await;
    assert_eq!(available_version(&result).as_deref(), Some("1.1.0"));
}

#[gpui::test]
async fn not_modified_keeps_cached_result(cx: &mut TestAppContext) {
    let cached = CheckResult::Available(Release {
        version: version("1.1.0"),
        html_url: "https://github.com/mhosseinab/pustman/releases/tag/v1.1.0".into(),
        notes_markdown: "Notes".into(),
        published_at: None,
    });
    let state = UpdateState {
        last_checked_at: Some(10),
        etag: Some("\"abc\"".into()),
        result: Some(cached.clone()),
        candidates: None,
    };
    let (result, next, transport) = run(
        cx,
        304,
        String::new(),
        &state,
        "1.0.0",
        &settings(UpdateChannel::Stable, None),
    )
    .await;
    assert_eq!(result, cached);
    assert_eq!(next.result, Some(cached));
    assert_eq!(next.etag.as_deref(), Some("\"abc\""));
    let requests = transport.requests();
    let sent = requests
        .first()
        .and_then(|request| {
            request
                .headers
                .iter()
                .find(|header| header.name == "If-None-Match")
        })
        .map(|header| header.value.clone());
    assert_eq!(sent.as_deref(), Some("\"abc\""));
}

#[gpui::test]
async fn skipped_version_is_not_offered(cx: &mut TestAppContext) {
    let body = list(&[
        release_json("v1.2.0", false, false),
        release_json("v1.1.0", false, false),
    ]);
    let (result, _, _) = run(
        cx,
        200,
        body,
        &UpdateState::default(),
        "1.0.0",
        &settings(UpdateChannel::Stable, Some("1.2.0")),
    )
    .await;
    assert_eq!(result, CheckResult::UpToDate);
}

#[gpui::test]
async fn current_newer_than_all_releases_is_up_to_date(cx: &mut TestAppContext) {
    let body = list(&[
        release_json("v1.0.0", false, false),
        release_json("v1.0.0-beta.4", false, true),
    ]);
    let (result, _, _) = run(
        cx,
        200,
        body,
        &UpdateState::default(),
        "1.0.0",
        &settings(UpdateChannel::Beta, None),
    )
    .await;
    assert_eq!(result, CheckResult::UpToDate);
}

#[gpui::test]
async fn request_has_no_identifying_headers(cx: &mut TestAppContext) {
    let (_, _, transport) = run(
        cx,
        200,
        "[]".into(),
        &UpdateState::default(),
        "1.0.0",
        &settings(UpdateChannel::Stable, None),
    )
    .await;
    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    let Some(request) = requests.first() else {
        return;
    };
    assert_eq!(request.url.as_str(), RELEASES_URL);
    assert!(request.settings.disable_cookie_jar);
    let mut names: Vec<(String, String)> = request
        .headers
        .iter()
        .map(|header| (header.name.to_ascii_lowercase(), header.value.clone()))
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            ("accept".into(), "application/vnd.github+json".into()),
            ("user-agent".into(), "Pustman".into()),
        ]
    );
    assert!(matches!(request.body, RequestBody::None));
}
