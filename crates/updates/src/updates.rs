//! `updates` — what version this app is and whether GitHub has a newer release.
//!
//! [`release_check`] holds the pure parts (which release to offer, how the request
//! looks, what is cached) and the one network call, made through whatever
//! [`http_engine::Transport`] the caller hands in — in the app, a `ReqwestTransport`
//! on `gpui_tokio` without the cookie jar. [`update_scheduler`] runs it on a schedule
//! and for Help › Check for Updates; [`update_pill`] shows its answer in the status bar
//!.

pub mod contribute;
pub mod release_check;
pub mod update_pill;
pub mod update_scheduler;

use std::sync::LazyLock;

use semver::Version;
use settings::{Setting, Settings, UpdateChannel};

pub use contribute::ContributeCard;
pub use update_pill::UpdatePill;
pub use update_scheduler::UpdateChecker;

pub use release_check::{
    Candidate, CheckErrorKind, CheckResult, NOTES_LIMIT, RELEASES_URL, Release, UpdateState, check,
    load_state, release_request, save_state,
};

/// Where every "get the new version" action sends the user.
pub const DOWNLOAD_PAGE_URL: &str = "https://mhosseinab.github.io/pustman/";

/// The workspace version, which release tags (`v<semver>`) are compared against.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

static PARSED_CURRENT_VERSION: LazyLock<Version> =
    LazyLock::new(|| Version::parse(CURRENT_VERSION).unwrap_or_else(|_| Version::new(0, 0, 0)));

/// [`CURRENT_VERSION`] parsed. Cargo only accepts semver package versions, so the
/// `0.0.0` fallback is unreachable in practice.
pub fn current_version() -> &'static Version {
    &PARSED_CURRENT_VERSION
}

/// The `updates.*` settings with the channel resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateSettings {
    pub check: bool,
    pub channel: UpdateChannel,
    /// `None` also when the stored text is not a version: nothing can equal it.
    pub skipped_version: Option<Version>,
}

impl UpdateSettings {
    /// Resolve `settings` for an app running `current`: an unset channel is beta while
    /// `current` is a pre-release, else stable.
    pub fn resolve(settings: &settings::UpdatesSettings, current: &Version) -> Self {
        let automatic = if current.pre.is_empty() {
            UpdateChannel::Stable
        } else {
            UpdateChannel::Beta
        };
        Self {
            check: settings.check,
            channel: settings.channel.unwrap_or(automatic),
            skipped_version: settings
                .skipped_version
                .as_deref()
                .and_then(|text| Version::parse(text.trim().trim_start_matches('v')).ok()),
        }
    }
}

impl Setting for UpdateSettings {
    fn from_settings(settings: &Settings) -> Self {
        Self::resolve(&settings.updates, current_version())
    }
}

/// Install the app's update check: the checker sending through `transport`
/// (skips are written to `settings_file`), the `updates::CheckForUpdates` handler, and
/// the pill in every workspace window's status bar. Call after `workspace::init`; hand
/// the local store over with [`UpdateChecker::attach_store`] once it opens.
pub fn init(
    transport: std::sync::Arc<dyn http_engine::Transport>,
    settings_file: std::path::PathBuf,
    cx: &mut gpui::App,
) -> gpui::Entity<UpdateChecker> {
    let checker = UpdateChecker::install(transport, settings_file, cx);
    cx.on_action(update_scheduler::check_for_updates_action);
    update_pill::init(cx);
    contribute::init(checker.clone(), cx);
    checker
}
