//! When the release check runs, and what the app does with its answer.
//!
//! [`UpdateChecker`] is the app's one checker: the first background check runs
//! [`FIRST_CHECK_DELAY`] after launch (or later, when the last check is younger than
//! [`CHECK_INTERVAL`]), then every [`CHECK_INTERVAL`], on GPUI timers in a task the
//! checker keeps. With `updates.check` off it makes no request at all. A background
//! failure is logged at debug and nothing else: the status bar pill is the only
//! background signal. Help › Check for Updates ([`CheckForUpdates`]) always ends in a
//! toast — up to date, available, or the error.
//!
//! `Decision:` "Skip this version" writes `updates.skipped_version` into the user
//! settings file (plain JSON, as `settings::merge` reads it) and reloads the store, so
//! the skip is the same setting a user could type and survives a relaunch.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow};
use gpui::{
    App, AppContext as _, Context, Entity, Global, Subscription, Task, TaskExt as _, WeakEntity,
};
use http_engine::Transport;
use pustman_actions::updates::CheckForUpdates;
use settings::{Setting, SettingsStore};
use storage::LocalStore;
use ui::Severity;
use workspace::Workspace;

use crate::{
    CheckErrorKind, CheckResult, Release, UpdateSettings, UpdateState, check, current_version,
    load_state, save_state,
};

/// How long after launch the first background check waits.
pub const FIRST_CHECK_DELAY: Duration = Duration::from_secs(30);

/// How often the background check runs.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// The app's one [`UpdateChecker`], reachable from the action and every pill.
struct GlobalUpdateChecker(Entity<UpdateChecker>);

impl Global for GlobalUpdateChecker {}

/// See the module docs.
pub struct UpdateChecker {
    transport: Arc<dyn Transport>,
    store: Option<Arc<Mutex<LocalStore>>>,
    settings_file: PathBuf,
    state: UpdateState,
    available: Option<Release>,
    check_enabled: bool,
    /// The background cadence; replacing or dropping it stops it.
    scheduled: Option<Task<()>>,
    /// The state load when the store attaches.
    loading: Option<Task<()>>,
    /// The attached store's state has loaded (or failed to).
    state_loaded: bool,
    /// This session has a current answer: a check finished, or the loaded one is younger
    /// than [`CHECK_INTERVAL`] so none is due yet.
    answered: bool,
    /// Counts the checks started; a check's answer applies only if no later check
    /// started meanwhile, so a slow background check cannot overwrite a newer answer.
    check_generation: u64,
    _settings_observer: Subscription,
}

impl UpdateChecker {
    /// Install the app's checker: it sends through `transport` (in the app a
    /// `ReqwestTransport` without a cookie jar) and writes skips to `settings_file`.
    /// The state stays in memory until [`Self::attach_store`].
    pub fn install(
        transport: Arc<dyn Transport>,
        settings_file: PathBuf,
        cx: &mut App,
    ) -> Entity<Self> {
        UpdateSettings::register(cx);
        let checker = cx.new(|cx| {
            let check_enabled = UpdateSettings::get_global(cx).check;
            let mut checker = Self {
                transport,
                store: None,
                settings_file,
                state: UpdateState::default(),
                available: None,
                check_enabled,
                scheduled: None,
                loading: None,
                state_loaded: false,
                answered: false,
                check_generation: 0,
                _settings_observer: cx.observe_global::<SettingsStore>(Self::settings_changed),
            };
            checker.schedule(cx);
            checker
        });
        cx.set_global(GlobalUpdateChecker(checker.clone()));
        checker
    }

    /// The installed checker, if any.
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalUpdateChecker>()
            .map(|global| global.0.clone())
    }

    /// The transport the checks send through (the contribute card's count reuses it).
    pub fn transport(&self) -> Arc<dyn Transport> {
        Arc::clone(&self.transport)
    }

    /// The local store, once attached.
    pub fn store(&self) -> Option<Arc<Mutex<LocalStore>>> {
        self.store.clone()
    }

    /// The user settings file skips (and the contribute card's opt-out) are written to.
    pub fn settings_file(&self) -> &std::path::Path {
        &self.settings_file
    }

    /// Whether the update state has settled for this session: the cached offer has
    /// loaded, and either a current answer exists or `updates.check` is off. The
    /// contribute card waits for this so it never appears and then gives way to the pill.
    pub fn settled(&self) -> bool {
        self.state_loaded && (self.answered || !self.check_enabled)
    }

    /// Whether `updates.check` is on: off means no GitHub traffic at all.
    pub fn check_enabled(&self) -> bool {
        self.check_enabled
    }

    /// The release the pill offers, if any.
    pub fn available(&self) -> Option<&Release> {
        self.available.as_ref()
    }

    /// Use `store` for the check's state from now on: load what the last run kept, show
    /// a cached offer that still applies, and time the next check from its last one.
    pub fn attach_store(&mut self, store: Arc<Mutex<LocalStore>>, cx: &mut Context<Self>) {
        self.store = Some(Arc::clone(&store));
        cx.notify();
        let load = cx.background_spawn(async move {
            let store = store
                .lock()
                .map_err(|_| anyhow!("the local store is poisoned"))?;
            load_state(&store)
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let state = load.await;
            let updated = this.update(cx, |this, cx| {
                match state {
                    Ok(state) => {
                        if this.state.last_checked_at.is_none() {
                            let settings = UpdateSettings::get_global(cx).clone();
                            if let Some(CheckResult::Available(release)) = &state.result
                                && settings.check
                                && still_offered(release, &settings)
                                && fits_channel(release, state.candidates.as_deref(), &settings)
                            {
                                this.available = Some(release.clone());
                            }
                            this.state = state;
                        }
                    }
                    Err(error) => log::debug!("update state not loaded: {error:#}"),
                }
                this.state_loaded = true;
                if this.state.last_checked_at.is_some_and(|last| {
                    let age = now_secs().saturating_sub(last);
                    (0..interval_secs()).contains(&age)
                }) {
                    this.answered = true;
                }
                this.schedule(cx);
                cx.notify();
            });
            if updated.is_err() {
                // The checker is gone with the app.
            }
        }));
    }

    /// (Re)start the background cadence, or stop it when `updates.check` is off.
    fn schedule(&mut self, cx: &mut Context<Self>) {
        if !self.check_enabled {
            self.scheduled = None;
            return;
        }
        let first = self
            .state
            .last_checked_at
            .map_or(FIRST_CHECK_DELAY, |last| {
                let due = last.saturating_add(interval_secs());
                let wait = u64::try_from(due.saturating_sub(now_secs())).unwrap_or(0);
                Duration::from_secs(wait).max(FIRST_CHECK_DELAY)
            });
        self.scheduled = Some(cx.spawn(async move |this, cx| {
            let mut delay = first;
            loop {
                cx.background_executor().timer(delay).await;
                delay = CHECK_INTERVAL;
                let Ok(run) = this.update(cx, |this, cx| this.run_check(cx)) else {
                    return;
                };
                let result = run.await;
                if let CheckResult::Error(kind) = &result {
                    log::debug!("background update check failed: {kind:?}");
                }
            }
        }));
    }

    /// One check now. Its answer updates the pill (an error keeps the last answer) and
    /// is returned for the caller to report.
    pub fn run_check(&mut self, cx: &mut Context<Self>) -> Task<CheckResult> {
        self.check_generation += 1;
        let generation = self.check_generation;
        let transport = Arc::clone(&self.transport);
        let state = self.state.clone();
        let store = self.store.clone();
        let settings = UpdateSettings::get_global(cx).clone();
        let checked = cx.background_spawn(async move {
            let (result, next) = check(
                transport.as_ref(),
                &state,
                current_version(),
                &settings,
                now_secs(),
            )
            .await;
            if let Some(store) = store {
                let saved = store
                    .lock()
                    .map_err(|_| anyhow!("the local store is poisoned"))
                    .and_then(|store| save_state(&store, &next));
                if let Err(error) = saved {
                    log::debug!("update state not saved: {error:#}");
                }
            }
            (result, next)
        });
        cx.spawn(async move |this, cx| {
            let (result, next) = checked.await;
            let applied = this.update(cx, |this, cx| {
                if generation != this.check_generation {
                    // A later check started while this one ran; its answer is newer.
                    return;
                }
                this.state = next;
                this.answered = true;
                match &result {
                    CheckResult::Available(release) => this.available = Some(release.clone()),
                    CheckResult::UpToDate => this.available = None,
                    CheckResult::Error(_) => {}
                }
                cx.notify();
            });
            if applied.is_err() {
                // The checker is gone; the answer still goes to the caller.
            }
            result
        })
    }

    /// Stop offering `version`: `updates.skipped_version` is written to the user
    /// settings file and reloaded, so only a newer release shows it again. The pill
    /// hides once the write succeeded; a failed write keeps it.
    pub fn skip(&mut self, version: &semver::Version, cx: &mut Context<Self>) -> Task<Result<()>> {
        let path = self.settings_file.clone();
        let skipped = version.clone();
        let version = version.to_string();
        let written = cx.background_spawn(async move { write_skipped_version(&path, &version) });
        cx.spawn(async move |this, cx| {
            let text = written.await?;
            this.update(cx, |this, cx| {
                if this
                    .available
                    .as_ref()
                    .is_some_and(|release| release.version <= skipped)
                {
                    this.available = None;
                    cx.notify();
                }
            })?;
            cx.update(|cx| SettingsStore::reload(cx, Some(&text)))
                .context("the settings could not be reloaded")?;
            Ok(())
        })
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let settings = UpdateSettings::get_global(cx).clone();
        if self
            .available
            .as_ref()
            .is_some_and(|release| !still_offered(release, &settings))
        {
            self.available = None;
            cx.notify();
        }
        if settings.check != self.check_enabled {
            self.check_enabled = settings.check;
            self.schedule(cx);
            cx.notify();
        }
    }
}

/// Whether a cached offer still applies: newer than this app and than the skip.
fn still_offered(release: &Release, settings: &UpdateSettings) -> bool {
    release.version > *current_version()
        && settings
            .skipped_version
            .as_ref()
            .is_none_or(|skipped| release.version > *skipped)
}

/// Whether a cached offer fits the channel: on stable, neither a pre-release version
/// nor one the last release list flagged as a pre-release.
fn fits_channel(
    release: &Release,
    candidates: Option<&[crate::Candidate]>,
    settings: &UpdateSettings,
) -> bool {
    if settings.channel == settings::UpdateChannel::Beta {
        return true;
    }
    release.version.pre.is_empty()
        && candidates.is_none_or(|candidates| {
            !candidates.iter().any(|candidate| {
                candidate.prerelease && candidate.release.version == release.version
            })
        })
}

fn interval_secs() -> i64 {
    i64::try_from(CHECK_INTERVAL.as_secs()).unwrap_or(i64::MAX)
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or(0)
}

/// Set `updates.skipped_version` in the user settings file at `path` (created when
/// missing) and return the new text. A file that is not JSON is left alone.
fn write_skipped_version(path: &std::path::Path, version: &str) -> Result<String> {
    write_user_setting(path, &["updates", "skipped_version"], version.into())
}

/// Set the key at `key_path` (objects created as needed) in the user settings file at
/// `path` (created when missing) and return the new text. A file that is not JSON, or
/// where a parent key is not an object, is left alone. A symlinked file keeps its link.
pub(crate) fn write_user_setting(
    path: &std::path::Path,
    key_path: &[&str],
    value: serde_json::Value,
) -> Result<String> {
    let mut root = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .context("settings.json is not valid JSON, so the setting was not saved")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(error) => return Err(error).context("settings.json could not be read"),
    };
    let Some((last, parents)) = key_path.split_last() else {
        return Err(anyhow!("no settings key to write"));
    };
    let mut object = root
        .as_object_mut()
        .context("settings.json is not a JSON object, so the setting was not saved")?;
    for parent in parents {
        object = object
            .entry(*parent)
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .with_context(|| {
                format!(
                    "`{parent}` in settings.json is not an object, so the setting was not saved"
                )
            })?;
    }
    object.insert((*last).into(), value);
    let text = serde_json::to_string_pretty(&root)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("the settings folder could not be created")?;
    }
    // A symlinked settings.json (dotfiles) must stay a symlink: replace its target.
    let target = match std::fs::canonicalize(path) {
        Ok(target) => target,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => path.to_path_buf(),
        Err(error) => return Err(error).context("settings.json could not be resolved"),
    };
    let folder = match target.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder.to_path_buf(),
        _ => PathBuf::from("."),
    };
    // A unique temporary file per write, so two writes in flight never share one.
    let mut temporary = tempfile::Builder::new()
        .prefix(".settings.json.")
        .suffix(".tmp")
        .tempfile_in(&folder)
        .context("settings.json could not be written")?;
    {
        use std::io::Write as _;
        let file = temporary.as_file_mut();
        file.write_all(text.as_bytes())
            .context("settings.json could not be written")?;
        // Keep the user's permissions (a private 0600 file stays private).
        match std::fs::metadata(&target) {
            Ok(metadata) => file
                .set_permissions(metadata.permissions())
                .context("settings.json could not be written")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("settings.json could not be read"),
        }
        file.sync_all()
            .context("settings.json could not be written")?;
    }
    temporary
        .persist(&target)
        .map_err(|error| error.error)
        .context("settings.json could not be replaced")?;
    // The rename is durable only once the folder entry is on disk.
    #[cfg(unix)]
    std::fs::File::open(&folder)
        .and_then(|folder| folder.sync_all())
        .context("the settings folder could not be synced")?;
    Ok(text)
}

/// The toast text for a manual check's answer.
pub fn manual_check_message(result: &CheckResult) -> (String, Severity) {
    manual_check_message_with_skip(result, None)
}

/// [`manual_check_message`], naming `skipped` when it is newer than this app: the
/// check found nothing to offer because the user skipped it.
pub fn manual_check_message_with_skip(
    result: &CheckResult,
    skipped: Option<&semver::Version>,
) -> (String, Severity) {
    if let (CheckResult::UpToDate, Some(skipped)) = (result, skipped)
        && skipped > current_version()
    {
        return (
            format!("You're up to date (skipped v{skipped})"),
            Severity::Success,
        );
    }
    match result {
        CheckResult::UpToDate => (
            format!("You're up to date (v{})", current_version()),
            Severity::Success,
        ),
        CheckResult::Available(release) => (
            format!("Update available: v{}", release.version),
            Severity::Info,
        ),
        CheckResult::Error(kind) => {
            let why = match kind {
                CheckErrorKind::Network => "GitHub could not be reached".to_string(),
                CheckErrorKind::HttpStatus(status) => format!("GitHub answered HTTP {status}"),
                CheckErrorKind::InvalidResponse => "GitHub's answer was not understood".to_string(),
            };
            (
                format!("Couldn't check for updates: {why}"),
                Severity::Error,
            )
        }
    }
}

/// Run a manual check and report its answer as a toast on `workspace`.
pub fn check_for_updates(workspace: WeakEntity<Workspace>, cx: &mut App) {
    let Some(checker) = UpdateChecker::global(cx) else {
        let shown = workspace.update(cx, |workspace, cx| {
            workspace.show_toast(
                "Couldn't check for updates: the update check is not available",
                Severity::Error,
                None,
                cx,
            );
        });
        if shown.is_err() {
            // The window closed; there is nowhere to report.
        }
        return;
    };
    let skipped = UpdateSettings::get_global(cx).skipped_version.clone();
    let run = checker.update(cx, |checker, cx| checker.run_check(cx));
    cx.spawn(async move |cx| {
        let result = run.await;
        let (message, severity) = manual_check_message_with_skip(&result, skipped.as_ref());
        workspace.update(cx, |workspace, cx| {
            workspace.show_toast(message, severity, None, cx);
        })
    })
    .detach_and_log_err(cx);
}

/// The `updates::CheckForUpdates` answer: the active window's workspace gets the toast.
pub(crate) fn check_for_updates_action(_: &CheckForUpdates, cx: &mut App) {
    let Some(window) = workspace::action_window(cx) else {
        return;
    };
    // Deferred: the dispatch runs with the window on the update stack.
    cx.defer(move |cx| {
        let workspace = window.update(cx, |root, _, _| root.downcast::<Workspace>().ok());
        if let Ok(Some(workspace)) = workspace {
            check_for_updates(workspace.downgrade(), cx);
        }
    });
}

#[cfg(test)]
#[path = "update_scheduler_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "update_scheduler_review_tests.rs"]
mod review_tests;

#[cfg(test)]
#[path = "update_scheduler_overlap_tests.rs"]
mod overlap_tests;
