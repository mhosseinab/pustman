//! The GitHub release check: one anonymous conditional GET, then a pure pick.
//!
//! Releases are untrusted input. Tags that are not `v<semver>` and drafts are ignored,
//! and release notes are kept as capped plain text, never rendered as HTML.

use std::time::Duration;

use anyhow::Result;
use http_engine::{Header, RequestBody, ResolvedRequest, ResponseBody, SendSettings, Transport};
use semver::Version;
use serde::{Deserialize, Serialize};
use settings::UpdateChannel;
use storage::LocalStore;

use crate::UpdateSettings;

/// The releases the check reads, newest first as GitHub lists them.
pub const RELEASES_URL: &str =
    "https://api.github.com/repos/mhosseinab/pustman/releases?per_page=20";

/// Release notes longer than this are cut (on a character boundary).
pub const NOTES_LIMIT: usize = 16 * 1024;

const KV_LAST_CHECKED_AT: &str = "updates.last_checked_at";
const KV_ETAG: &str = "updates.etag";
const KV_RESULT: &str = "updates.result";
const KV_CANDIDATES: &str = "updates.candidates";

/// Where release pages may point; anything else is replaced by the tag's page.
const RELEASE_PAGE_PREFIX: &str = "/mhosseinab/pustman/releases/";

/// Longer `ETag`s are not kept: a sane one is a short quoted hash.
const ETAG_LIMIT: usize = 256;

/// A release the user may be offered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub html_url: String,
    /// The release body as plain text: control characters removed, capped at
    /// [`NOTES_LIMIT`].
    pub notes_markdown: String,
    pub published_at: Option<String>,
}

/// Why a check produced no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckErrorKind {
    /// The request never got a response (DNS, connect, TLS, timeout, …).
    Network,
    /// GitHub answered with a status other than 200 or 304 (rate limit included).
    HttpStatus(u16),
    /// The response was not the release list this check understands.
    InvalidResponse,
}

/// What one check concluded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckResult {
    UpToDate,
    Available(Release),
    Error(CheckErrorKind),
}

/// What the check keeps between runs, in the local store's `kv` table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateState {
    /// Unix seconds of the last attempt, successful or not.
    pub last_checked_at: Option<i64>,
    /// The `ETag` of the last 200, sent back as `If-None-Match`.
    pub etag: Option<String>,
    /// The last successful result; an error never replaces it.
    pub result: Option<CheckResult>,
    /// Every usable release of the last 200, so a 304 can pick again under the
    /// current channel and skipped version.
    pub candidates: Option<Vec<Candidate>>,
}

/// A non-draft `v<semver>` release from the last list, already sanitized.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub release: Release,
    pub prerelease: bool,
}

/// One entry of GitHub's release list, only the fields the check reads.
#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
}

/// The release request. It carries no identifiers, cookies or credentials: only the
/// fixed `User-Agent` GitHub requires, the API media type, and `If-None-Match`.
pub fn release_request(etag: Option<&str>) -> Result<ResolvedRequest> {
    github_request(RELEASES_URL, etag)
}

/// An anonymous GitHub API GET of `url` with the release check's headers and settings;
/// the contribute card's issue count goes out the same way.
pub(crate) fn github_request(url: &str, etag: Option<&str>) -> Result<ResolvedRequest> {
    let mut headers = vec![
        Header::new("User-Agent", "Pustman"),
        Header::new("Accept", "application/vnd.github+json"),
    ];
    if let Some(etag) = etag {
        headers.push(Header::new("If-None-Match", etag));
    }
    let settings = SendSettings {
        timeout: Duration::from_secs(30),
        disable_cookie_jar: true,
        ..SendSettings::default()
    };
    Ok(ResolvedRequest::new(
        api_model::Method::Get,
        url,
        headers,
        RequestBody::None,
        settings,
    )?)
}

/// Run one check and return what to persist; its `result` is the answer to show
/// unless the check failed, in which case the answer is returned separately.
///
/// A 304 picks again from the cached candidates under the current settings (older
/// state without candidates re-filters the cached result). A failure keeps the cached ETag and result.
pub async fn check(
    transport: &dyn Transport,
    state: &UpdateState,
    current: &Version,
    settings: &UpdateSettings,
    now: i64,
) -> (CheckResult, UpdateState) {
    let mut next = UpdateState {
        last_checked_at: Some(now),
        ..state.clone()
    };
    let request = match release_request(state.etag.as_deref()) {
        Ok(request) => request,
        Err(_) => return (CheckResult::Error(CheckErrorKind::InvalidResponse), next),
    };
    let response = match transport.send(request).await {
        Ok(response) => response,
        Err(_) => return (CheckResult::Error(CheckErrorKind::Network), next),
    };
    let result = match response.status {
        304 => match (&state.candidates, &state.result) {
            (Some(candidates), _) => pick_release(candidates, current, settings),
            (None, result) => match result {
                Some(CheckResult::Available(release)) if offerable(release, current, settings) => {
                    CheckResult::Available(release.clone())
                }
                Some(_) => CheckResult::UpToDate,
                // Nothing cached to keep: ask again without the ETag next time.
                None => {
                    next.etag = None;
                    return (CheckResult::Error(CheckErrorKind::InvalidResponse), next);
                }
            },
        },
        200 => {
            let ResponseBody::Bytes(bytes) = &response.body else {
                return (CheckResult::Error(CheckErrorKind::InvalidResponse), next);
            };
            let Ok(releases) = serde_json::from_slice::<Vec<GithubRelease>>(bytes) else {
                return (CheckResult::Error(CheckErrorKind::InvalidResponse), next);
            };
            next.etag = response
                .headers
                .iter()
                .find(|header| header.name.eq_ignore_ascii_case("etag"))
                .map(|header| header.value.clone())
                .filter(|etag| valid_etag(etag));
            let candidates = candidates(releases);
            let result = pick_release(&candidates, current, settings);
            next.candidates = Some(candidates);
            result
        }
        status => return (CheckResult::Error(CheckErrorKind::HttpStatus(status)), next),
    };
    next.result = Some(result.clone());
    (result, next)
}

fn offerable(release: &Release, current: &Version, settings: &UpdateSettings) -> bool {
    release.version > *current
        && (settings.channel == UpdateChannel::Beta || release.version.pre.is_empty())
        && settings
            .skipped_version
            .as_ref()
            .is_none_or(|skipped| release.version > *skipped)
}

/// The newest release greater than `current` the settings allow, or `UpToDate`.
/// Skipping a version also skips everything older than it.
fn pick_release(
    candidates: &[Candidate],
    current: &Version,
    settings: &UpdateSettings,
) -> CheckResult {
    candidates
        .iter()
        .filter(|candidate| settings.channel == UpdateChannel::Beta || !candidate.prerelease)
        .map(|candidate| &candidate.release)
        .filter(|release| offerable(release, current, settings))
        .max_by(|left, right| left.version.cmp(&right.version))
        .map_or(CheckResult::UpToDate, |release| {
            CheckResult::Available(release.clone())
        })
}

/// The non-draft `v<semver>` releases, with url and notes sanitized.
fn candidates(releases: Vec<GithubRelease>) -> Vec<Candidate> {
    releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let version = Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
            Some(Candidate {
                prerelease: release.prerelease,
                release: Release {
                    html_url: release_page(&release.html_url, &release.tag_name),
                    version,
                    notes_markdown: plain_notes(release.body.as_deref().unwrap_or_default()),
                    published_at: release.published_at,
                },
            })
        })
        .collect()
}

/// `html_url` when it is an https page of this repo's releases on github.com, else
/// the page of `tag` (already validated as `v<semver>`, so safe in a path).
fn release_page(html_url: &str, tag: &str) -> String {
    let trusted = url::Url::parse(html_url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().starts_with(RELEASE_PAGE_PREFIX)
    });
    if trusted {
        html_url.to_string()
    } else {
        format!("https://github.com{RELEASE_PAGE_PREFIX}tag/{tag}")
    }
}

/// An `ETag` worth sending back: non-empty, at most [`ETAG_LIMIT`] bytes, visible ASCII.
fn valid_etag(etag: &str) -> bool {
    !etag.is_empty() && etag.len() <= ETAG_LIMIT && etag.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Zero-width, joiner, direction and BOM characters: invisible, and able to make
/// notes read differently from what they contain.
fn is_format_control(character: char) -> bool {
    matches!(
        character,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
    )
}

/// `body` without control or format characters (newlines and tabs kept), cut to
/// [`NOTES_LIMIT`] bytes on a character boundary.
fn plain_notes(body: &str) -> String {
    let mut notes = String::new();
    for character in body
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .filter(|character| !is_format_control(*character))
    {
        if notes.len() + character.len_utf8() > NOTES_LIMIT {
            break;
        }
        notes.push(character);
    }
    notes
}

/// Read the check's state from `kv`. Unreadable values read as absent.
pub fn load_state(store: &LocalStore) -> Result<UpdateState> {
    let mut state = UpdateState::default();
    for row in store.kv().list()? {
        match row.key.as_str() {
            KV_LAST_CHECKED_AT => state.last_checked_at = row.value.parse().ok(),
            KV_ETAG => state.etag = Some(row.value),
            KV_RESULT => state.result = serde_json::from_str(&row.value).ok(),
            KV_CANDIDATES => state.candidates = serde_json::from_str(&row.value).ok(),
            _ => {}
        }
    }
    // The kv table is no more trusted than the network: apply the same rules again.
    if let Some(CheckResult::Available(release)) = &mut state.result {
        resanitize(release);
    }
    for candidate in state.candidates.iter_mut().flatten() {
        resanitize(&mut candidate.release);
    }
    Ok(state)
}

/// The url and notes rules a fresh release list gets.
fn resanitize(release: &mut Release) {
    release.html_url = release_page(&release.html_url, &format!("v{}", release.version));
    release.notes_markdown = plain_notes(&release.notes_markdown);
}

/// Write the check's state to `kv`; absent values delete their row.
pub fn save_state(store: &LocalStore, state: &UpdateState) -> Result<()> {
    let kv = store.kv();
    match state.last_checked_at {
        Some(at) => kv.insert(KV_LAST_CHECKED_AT, &at.to_string())?,
        None => kv.delete(KV_LAST_CHECKED_AT)?,
    }
    match &state.etag {
        Some(etag) => kv.insert(KV_ETAG, etag)?,
        None => kv.delete(KV_ETAG)?,
    }
    match &state.result {
        Some(result) => kv.insert(KV_RESULT, &serde_json::to_string(result)?)?,
        None => kv.delete(KV_RESULT)?,
    }
    match &state.candidates {
        Some(candidates) => kv.insert(KV_CANDIDATES, &serde_json::to_string(candidates)?)?,
        None => kv.delete(KV_CANDIDATES)?,
    }
    Ok(())
}

#[cfg(test)]
#[path = "release_check_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "release_check_hardening_tests.rs"]
mod hardening_tests;
