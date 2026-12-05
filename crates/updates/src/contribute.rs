//! The contribute card at the bottom of the Welcome view, and Help › Contribute… (
//! board "SPEC · Updates & Contribute", states 3 and 4).
//!
//! The card invites users with spare AI-agent tokens to point their agent at an open
//! issue. It shows only when all of these hold: the update state has settled (the cached
//! offer loaded, and the first release check finished or checks are off — see
//! [`UpdateChecker::settled`]), the `contribute_prompt` setting is on,
//! the app was used on at least [`DAYS_BEFORE_PROMPT`] distinct days, it is not snoozed
//! ([Not now], [`SNOOZE`]), it was never dismissed (Don't show again), and the update
//! pill has not been visible in this session — the pill is the louder signal, so the two
//! never compete. The day counter, snooze and dismissal live in the local store's `kv`
//! table.
//!
//! The "N issues tagged help wanted" line comes from one anonymous GitHub search, sent
//! like the release check (same transport, same headers) at most once per
//! [`COUNT_INTERVAL`], and only while `updates.check` is on: that one switch turns off
//! all GitHub traffic. A failed count shows the card without a number and no error.
//!
//! `Decision:` the count is its own line under the body text, as the spec says; the
//! board draws it inline at the end of the body.
//!
//! Each change writes only the `kv` keys it owns, so a write built from an older
//! snapshot (a count landing late) can never undo Not now or Don't show again.
//!
//! `Decision:` Don't show again also writes `contribute_prompt: false` into the user
//! settings file (the same symlink-safe writer as Skip this version), so the opt-out is
//! visible and reversible where users look for it. The `kv` flag is what makes it
//! permanent: it holds even if the settings write fails or the key is later removed.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow};
use gpui::{App, ClickEvent, Entity, Role, Subscription, Task, TaskExt as _, WeakEntity};
use http_engine::{ResponseBody, Transport};
use pustman_actions::updates::OpenContribute;
use serde::Deserialize;
use settings::{Setting, Settings, SettingsStore};
use storage::LocalStore;
use ui::prelude::*;
use workspace::Workspace;

use crate::release_check::github_request;
use crate::update_scheduler::{UpdateChecker, write_user_setting};

/// The guide [Browse issues] and Help › Contribute… open.
pub const CONTRIBUTE_GUIDE_URL: &str =
    "https://github.com/mhosseinab/pustman/blob/main/CONTRIBUTING.md#contributing-with-an-ai-agent";

/// The search behind the help-wanted count:
/// `repo:mhosseinab/pustman is:issue is:open label:"help wanted"`.
pub const HELP_WANTED_URL: &str = "https://api.github.com/search/issues?q=repo:mhosseinab/pustman+is:issue+is:open+label:%22help%20wanted%22&per_page=1";

/// Distinct days of use before the card first shows.
pub const DAYS_BEFORE_PROMPT: u32 = 7;

/// How long [Not now] hides the card.
pub const SNOOZE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How often the help-wanted count is fetched at most.
pub const COUNT_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// The card's debug selector and element id.
pub const CONTRIBUTE_CARD_SELECTOR: &str = "welcome-contribute-card";
/// The count line's debug selector.
pub const CONTRIBUTE_COUNT_SELECTOR: &str = "welcome-contribute-count";

const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

const KV_DAYS_USED: &str = "contribute.days_used";
const KV_LAST_DAY: &str = "contribute.last_day";
const KV_SNOOZED_UNTIL: &str = "contribute.snoozed_until";
const KV_DISMISSED: &str = "contribute.dismissed";
const KV_COUNT: &str = "contribute.help_wanted_count";
const KV_COUNT_CHECKED_AT: &str = "contribute.count_checked_at";

/// What the card keeps between runs, in `kv`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContributeState {
    /// Distinct days (UTC) the app was opened on.
    pub days_used: u32,
    /// The last counted day, in days since the Unix epoch.
    pub last_day: Option<i64>,
    /// Unix seconds until which [Not now] hides the card.
    pub snoozed_until: Option<i64>,
    /// Don't show again was chosen.
    pub dismissed: bool,
    /// The last fetched help-wanted count; `None` when unknown or the fetch failed.
    pub help_wanted_count: Option<u64>,
    /// Unix seconds of the last count attempt.
    pub count_checked_at: Option<i64>,
}

impl ContributeState {
    /// Count today as a day of use, once per day. Returns whether anything changed.
    pub fn record_use(&mut self, now: i64) -> bool {
        let today = now.div_euclid(SECONDS_PER_DAY);
        if self.last_day == Some(today) {
            return false;
        }
        self.last_day = Some(today);
        self.days_used = self.days_used.saturating_add(1);
        true
    }

    /// Whether the card may show at `now` (setting and pill aside).
    pub fn eligible(&self, now: i64) -> bool {
        !self.dismissed
            && self.days_used >= DAYS_BEFORE_PROMPT
            && self.snoozed_until.is_none_or(|until| now >= until)
    }

    /// Hide the card for [`SNOOZE`] from `now`.
    pub fn snooze(&mut self, now: i64) {
        self.snoozed_until = Some(now.saturating_add(secs(SNOOZE)));
    }

    /// Whether the count should be fetched again at `now`.
    pub fn count_due(&self, now: i64) -> bool {
        self.count_checked_at
            .is_none_or(|at| now.saturating_sub(at) >= secs(COUNT_INTERVAL) || now < at)
    }
}

/// Read the card's state from `kv`. Unreadable values read as absent.
pub fn load_contribute_state(store: &LocalStore) -> Result<ContributeState> {
    let mut state = ContributeState::default();
    for row in store.kv().list()? {
        match row.key.as_str() {
            KV_DAYS_USED => state.days_used = row.value.parse().unwrap_or(0),
            KV_LAST_DAY => state.last_day = row.value.parse().ok(),
            KV_SNOOZED_UNTIL => state.snoozed_until = row.value.parse().ok(),
            KV_DISMISSED => state.dismissed = row.value == "true",
            KV_COUNT => state.help_wanted_count = row.value.parse().ok(),
            KV_COUNT_CHECKED_AT => state.count_checked_at = row.value.parse().ok(),
            _ => {}
        }
    }
    Ok(state)
}

/// Write the card's state to `kv`; absent values delete their row.
pub fn save_contribute_state(store: &LocalStore, state: &ContributeState) -> Result<()> {
    save_contribute_keys(store, state, ALL_KEYS)
}

const ALL_KEYS: &[&str] = &[
    KV_DAYS_USED,
    KV_LAST_DAY,
    KV_SNOOZED_UNTIL,
    KV_DISMISSED,
    KV_COUNT,
    KV_COUNT_CHECKED_AT,
];
const USE_KEYS: &[&str] = &[KV_DAYS_USED, KV_LAST_DAY];
const SNOOZE_KEYS: &[&str] = &[KV_SNOOZED_UNTIL];
const DISMISS_KEYS: &[&str] = &[KV_DISMISSED];
const COUNT_KEYS: &[&str] = &[KV_COUNT, KV_COUNT_CHECKED_AT];

/// Write only `keys` of `state` to `kv`; absent values delete their row.
fn save_contribute_keys(store: &LocalStore, state: &ContributeState, keys: &[&str]) -> Result<()> {
    let kv = store.kv();
    let entries = [
        (KV_DAYS_USED, Some(state.days_used.to_string())),
        (KV_DISMISSED, state.dismissed.then(|| "true".to_string())),
        (KV_LAST_DAY, state.last_day.map(|value| value.to_string())),
        (
            KV_SNOOZED_UNTIL,
            state.snoozed_until.map(|value| value.to_string()),
        ),
        (
            KV_COUNT,
            state.help_wanted_count.map(|value| value.to_string()),
        ),
        (
            KV_COUNT_CHECKED_AT,
            state.count_checked_at.map(|value| value.to_string()),
        ),
    ];
    for (key, value) in entries {
        if !keys.contains(&key) {
            continue;
        }
        match value {
            Some(value) => kv.insert(key, &value)?,
            None => kv.delete(key)?,
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct SearchAnswer {
    total_count: u64,
}

/// Fetch the help-wanted count; `None` on any failure.
pub async fn fetch_help_wanted_count(transport: &dyn Transport) -> Option<u64> {
    let request = github_request(HELP_WANTED_URL, None).ok()?;
    let response = transport.send(request).await.ok()?;
    if response.status != 200 {
        return None;
    }
    let ResponseBody::Bytes(bytes) = &response.body else {
        return None;
    };
    serde_json::from_slice::<SearchAnswer>(bytes)
        .ok()
        .map(|answer| answer.total_count)
}

/// See the module docs. One per app, drawn in every Welcome's bottom slot.
pub struct ContributeCard {
    checker: Entity<UpdateChecker>,
    store: Option<Arc<Mutex<LocalStore>>>,
    /// `None` until the store's state has loaded: nothing shows before.
    state: Option<ContributeState>,
    /// The update pill was visible at some point this session.
    pill_seen: bool,
    /// A fixed clock for tests.
    now_override: Option<i64>,
    loading: Option<Task<()>>,
    counting: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ContributeCard {
    pub fn new(checker: Entity<UpdateChecker>, cx: &mut Context<Self>) -> Self {
        let pill_seen = checker.read(cx).available().is_some();
        let mut card = Self {
            checker: checker.clone(),
            store: None,
            state: None,
            pill_seen,
            now_override: None,
            loading: None,
            counting: None,
            _subscriptions: vec![
                cx.observe(&checker, |card, _, cx| card.checker_changed(cx)),
                cx.observe_global::<SettingsStore>(|card, cx| card.refresh(cx)),
            ],
        };
        card.checker_changed(cx);
        card
    }

    /// Use `now` as the clock from here on (tests).
    pub fn set_now(&mut self, now: i64, cx: &mut Context<Self>) {
        self.now_override = Some(now);
        self.refresh(cx);
    }

    fn now(&self) -> i64 {
        self.now_override.unwrap_or_else(now_secs)
    }

    /// The loaded state, if any.
    pub fn state(&self) -> Option<&ContributeState> {
        self.state.as_ref()
    }

    /// Whether the card shows now.
    pub fn visible(&self, cx: &App) -> bool {
        Settings::get_global(cx).contribute_prompt
            && !self.pill_seen
            && self.checker.read(cx).settled()
            && self
                .state
                .as_ref()
                .is_some_and(|state| state.eligible(self.now()))
    }

    fn checker_changed(&mut self, cx: &mut Context<Self>) {
        let (available, store) = {
            let checker = self.checker.read(cx);
            (checker.available().is_some(), checker.store())
        };
        if available && !self.pill_seen {
            self.pill_seen = true;
        }
        if self.store.is_none()
            && let Some(store) = store
        {
            self.attach_store(store, cx);
        }
        // The checker settling (or turning checks back on) can make the count due.
        self.refresh(cx);
    }

    fn attach_store(&mut self, store: Arc<Mutex<LocalStore>>, cx: &mut Context<Self>) {
        self.store = Some(Arc::clone(&store));
        let now = self.now();
        let load = cx.background_spawn(async move {
            let store = store
                .lock()
                .map_err(|_| anyhow!("the local store is poisoned"))?;
            let mut state = load_contribute_state(&store)?;
            if state.record_use(now) {
                save_contribute_keys(&store, &state, USE_KEYS)?;
            }
            anyhow::Ok(state)
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let state = load.await;
            let updated = this.update(cx, |card, cx| {
                match state {
                    Ok(state) => card.state = Some(state),
                    Err(error) => log::debug!("contribute state not loaded: {error:#}"),
                }
                card.refresh(cx);
            });
            if updated.is_err() {
                // The card is gone with the app.
            }
        }));
    }

    /// Redraw, and fetch the count when the card shows and the last one is stale.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let now = self.now();
        let due = self.visible(cx)
            && self.checker.read(cx).check_enabled()
            && self.counting.is_none()
            && self
                .state
                .as_ref()
                .is_some_and(|state| state.count_due(now));
        if !due {
            return;
        }
        let transport = self.checker.read(cx).transport();
        let store = self.store.clone();
        self.counting = Some(cx.spawn(async move |this, cx| {
            let count = fetch_help_wanted_count(transport.as_ref()).await;
            let updated = this.update(cx, |card, cx| {
                let state = card.state.as_mut()?;
                state.help_wanted_count = count;
                state.count_checked_at = Some(now);
                cx.notify();
                Some(state.clone())
            });
            if let (Ok(Some(state)), Some(store)) = (updated, store) {
                let saved = cx
                    .background_spawn(async move {
                        let store = store
                            .lock()
                            .map_err(|_| anyhow!("the local store is poisoned"))?;
                        save_contribute_keys(&store, &state, COUNT_KEYS)
                    })
                    .await;
                if let Err(error) = saved {
                    log::debug!("contribute count not saved: {error:#}");
                }
            }
            // Done: the next refresh may count again once COUNT_INTERVAL has passed.
            if this.update(cx, |card, _| card.counting = None).is_err() {
                // The card is gone with the app.
            }
        }));
    }

    /// [Not now]: hide for 30 days.
    pub fn not_now(&mut self, cx: &mut Context<Self>) -> Task<Result<()>> {
        let now = self.now();
        self.change_state(SNOOZE_KEYS, cx, move |state| state.snooze(now))
    }

    /// Don't show again: never show the card again, and turn `contribute_prompt` off.
    pub fn dont_show_again(&mut self, cx: &mut Context<Self>) -> Task<Result<()>> {
        let saved = self.change_state(DISMISS_KEYS, cx, |state| state.dismissed = true);
        let path = self.checker.read(cx).settings_file().to_path_buf();
        let written = cx.background_spawn(async move {
            write_user_setting(&path, &["contribute_prompt"], false.into())
        });
        // The kv flag and the settings write are independent: one failing never skips
        // the other, and the reload follows the write whatever the flag did.
        cx.spawn(async move |_, cx| {
            let saved = saved.await;
            let setting = match written.await {
                Ok(text) => cx
                    .update(|cx| SettingsStore::reload(cx, Some(&text)))
                    .context("settings.json was updated but could not be reloaded"),
                Err(error) => Err(error),
            };
            match (saved, setting) {
                (Ok(()), Ok(())) => Ok(()),
                (Err(saved), Ok(())) => Err(anyhow!(
                    "contribute_prompt is off in settings.json, but the dismissal was not \
                     stored ({saved:#})"
                )),
                (Ok(()), Err(setting)) => Err(anyhow!(
                    "the card is dismissed, but contribute_prompt could not be turned off \
                     ({setting:#})"
                )),
                (Err(saved), Err(setting)) => Err(anyhow!(
                    "neither the dismissal ({saved:#}) nor contribute_prompt ({setting:#}) \
                     was saved"
                )),
            }
        })
    }

    fn change_state(
        &mut self,
        keys: &'static [&'static str],
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ContributeState),
    ) -> Task<Result<()>> {
        let Some(state) = self.state.as_mut() else {
            return Task::ready(Ok(()));
        };
        change(state);
        let state = state.clone();
        cx.notify();
        let Some(store) = self.store.clone() else {
            return Task::ready(Ok(()));
        };
        cx.background_spawn(async move {
            let store = store
                .lock()
                .map_err(|_| anyhow!("the local store is poisoned"))?;
            save_contribute_keys(&store, &state, keys).context("the choice could not be saved")
        })
    }

    /// The help-wanted line, when the count is known.
    pub fn count_line(&self) -> Option<String> {
        let count = self.state.as_ref()?.help_wanted_count?;
        Some(match count {
            1 => "1 issue tagged help wanted".to_string(),
            count => format!("{count} issues tagged help wanted"),
        })
    }

    /// Run `choice`, turning a failed save into an error toast on the window's workspace.
    fn choose(
        &mut self,
        what: &'static str,
        choice: fn(&mut Self, &mut Context<Self>) -> Task<Result<()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace: Option<WeakEntity<Workspace>> = window
            .root::<Workspace>()
            .flatten()
            .map(|workspace| workspace.downgrade());
        let saved = choice(self, cx);
        cx.spawn(async move |_, cx| {
            if let Err(error) = saved.await
                && let Some(workspace) = workspace
            {
                workspace.update(cx, |workspace, cx| {
                    workspace.show_toast(
                        format!("Couldn't save {what}: {error:#}"),
                        Severity::Error,
                        None,
                        cx,
                    );
                })?;
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }
}

impl Render for ContributeCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible(cx) {
            return gpui::Empty.into_any_element();
        }
        let colors = cx.theme().colors();
        let on_not_now = cx.entity();
        let on_dismiss = cx.entity();
        v_flex()
            .id(CONTRIBUTE_CARD_SELECTOR)
            .debug_selector(|| CONTRIBUTE_CARD_SELECTOR.to_owned())
            .role(Role::Region)
            .aria_label(SharedString::new_static("Contribute to Pustman"))
            .w_full()
            .p(DynamicSpacing::Base16.rems(cx))
            .gap(DynamicSpacing::Base08.rems(cx))
            .rounded_md()
            .border_1()
            .border_color(colors.border_variant)
            .bg(colors.surface_background)
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .child(Icon::new(IconName::Zap).color(Color::Default))
                    .child(Label::new("Have spare AI tokens?").color(Color::Default)),
            )
            .child(
                Label::new(
                    "Point your agent at a Pustman issue — the repo ships AGENTS.md and a \
                     verify script so agents can contribute safely.",
                )
                .size(LabelSize::Small)
                .color(Color::Muted),
            )
            .children(self.count_line().map(|line| {
                div()
                    .debug_selector(|| CONTRIBUTE_COUNT_SELECTOR.to_owned())
                    .child(Label::new(line).size(LabelSize::Small).color(Color::Muted))
            }))
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .child(
                        Button::new("contribute-browse-issues", "Browse issues")
                            .style(ButtonStyle::Filled)
                            .on_click(|_: &ClickEvent, window, cx| {
                                window.dispatch_action(Box::new(OpenContribute), cx);
                            }),
                    )
                    .child(
                        Button::new("contribute-not-now", "Not now")
                            .style(ButtonStyle::Outlined)
                            .on_click(move |_: &ClickEvent, window, cx| {
                                on_not_now.update(cx, |card, cx| {
                                    card.choose("Not now", Self::not_now, window, cx);
                                });
                            }),
                    )
                    .child(
                        Button::new("contribute-dont-show-again", "Don't show again")
                            .style(ButtonStyle::Transparent)
                            .label_color(Color::Accent)
                            .on_click(move |_: &ClickEvent, window, cx| {
                                on_dismiss.update(cx, |card, cx| {
                                    card.choose(
                                        "Don't show again",
                                        Self::dont_show_again,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// Open the contribution guide (Help › Contribute…, [Browse issues]).
pub fn open_contribute(_: &OpenContribute, cx: &mut App) {
    cx.open_url(CONTRIBUTE_GUIDE_URL);
}

/// Install the card in the Welcome view's slot and the `updates::OpenContribute` handler.
pub(crate) fn init(checker: Entity<UpdateChecker>, cx: &mut App) {
    Settings::register(cx);
    cx.on_action(open_contribute);
    let card = cx.new(|cx| ContributeCard::new(checker, cx));
    workspace::set_welcome_card(card, cx);
}

fn secs(duration: Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "contribute_tests.rs"]
mod tests;
