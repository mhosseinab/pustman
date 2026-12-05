//! The contribute card: shown after seven days of use, snoozed by Not now, gone for good
//! after Don't show again, never beside the update pill, without a number when the count
//! fails, off with `contribute_prompt`; Help › Contribute opens the guide. Fake transport
//! and GPUI timers only.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, Transport};
use settings::SettingsStore;
use storage::LocalStore;
use ui::test_support::{draw_window, init_test};
use workspace::{WelcomeCard, Workspace};

use super::*;
use crate::update_scheduler::FIRST_CHECK_DELAY;

/// Noon on some day, so `± days` stays inside whole days.
const NOW: i64 = 20_000 * SECONDS_PER_DAY + SECONDS_PER_DAY / 2;

struct Fixture<'a> {
    card: Entity<ContributeCard>,
    store: Arc<Mutex<LocalStore>>,
    dir: tempfile::TempDir,
    cx: &'a mut VisualTestContext,
}

/// An app whose store has seen `days_used` days, the last one yesterday; the card's
/// clock reads [`NOW`]. The first release check has not run yet: see [`settle`].
fn card_after_days<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    days_used: u32,
    user_settings: Option<&str>,
) -> Fixture<'a> {
    let seeded = ContributeState {
        days_used,
        last_day: Some(NOW / SECONDS_PER_DAY - 1),
        ..ContributeState::default()
    };
    card_with_state(cx, transport, seeded, user_settings)
}

/// [`card_after_days`] with the store seeded with `seeded`.
fn card_with_state<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    seeded: ContributeState,
    user_settings: Option<&str>,
) -> Fixture<'a> {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let settings_file = dir.path().join("settings.json");
    let transport: Arc<dyn Transport> = Arc::new(transport.clone());
    let mut store = LocalStore::open_in_memory().unwrap_or_else(|error| panic!("store: {error}"));
    store
        .migrate()
        .unwrap_or_else(|error| panic!("migrate: {error}"));
    save_contribute_state(&store, &seeded).unwrap_or_else(|error| panic!("seed: {error}"));
    let store = Arc::new(Mutex::new(store));
    let card = cx.update(|cx| {
        init_test(cx);
        workspace::init(cx);
        if let Err(error) = SettingsStore::reload(cx, user_settings) {
            panic!("test settings must parse: {error}");
        }
        let checker = crate::init(transport, settings_file, cx);
        let card = cx
            .try_global::<WelcomeCard>()
            .and_then(|slot| slot.0.clone().downcast::<ContributeCard>().ok())
            .unwrap_or_else(|| panic!("the welcome slot holds the contribute card"));
        card.update(cx, |card, cx| card.set_now(NOW, cx));
        let attached = Arc::clone(&store);
        checker.update(cx, |checker, cx| checker.attach_store(attached, cx));
        card
    });
    let (_workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    Fixture {
        card,
        store,
        dir,
        cx,
    }
}

/// Let the first background release check run and finish.
fn settle(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(FIRST_CHECK_DELAY);
    cx.run_until_parked();
}

/// The help-wanted count requests the transport received.
fn count_requests(transport: &FakeTransport) -> Vec<http_engine::ResolvedRequest> {
    transport
        .requests()
        .into_iter()
        .filter(|request| request.url.as_str() == HELP_WANTED_URL)
        .collect()
}

fn visible(card: &Entity<ContributeCard>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| card.read(cx).visible(cx))
}

fn stored(store: &Arc<Mutex<LocalStore>>) -> ContributeState {
    let store = store
        .lock()
        .unwrap_or_else(|_| panic!("the store is not poisoned"));
    load_contribute_state(&store).unwrap_or_else(|error| panic!("load: {error}"))
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    draw_window(cx);
    cx.debug_bounds(selector).is_some()
}

/// Run `task` to completion and return its answer.
fn finish(task: gpui::Task<anyhow::Result<()>>, cx: &mut VisualTestContext) -> anyhow::Result<()> {
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    cx.update(|_, cx| {
        let slot = std::rc::Rc::clone(&slot);
        cx.spawn(async move |_| *slot.borrow_mut() = Some(task.await))
            .detach();
    });
    cx.run_until_parked();
    let answer = slot.borrow_mut().take();
    answer.unwrap_or_else(|| panic!("the task finished"))
}

/// The release check's answer when there is nothing newer.
const UP_TO_DATE: &str = "[]";
const COUNT_12: &str = r#"{"total_count":12,"incomplete_results":false,"items":[]}"#;

#[gpui::test]
fn card_hidden_before_seven_days(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let fixture = card_after_days(cx, &transport, 5, None);
    settle(fixture.cx);

    assert_eq!(stored(&fixture.store).days_used, 6, "today counts once");
    assert!(
        !visible(&fixture.card, fixture.cx),
        "six days are not enough"
    );
    assert!(!drawn(fixture.cx, CONTRIBUTE_CARD_SELECTOR));
    assert!(
        count_requests(&transport).is_empty(),
        "no count for a hidden card"
    );

    let mut seventh = stored(&fixture.store);
    seventh.record_use(NOW + SECONDS_PER_DAY);
    assert_eq!(seventh.days_used, 7);
    assert!(
        seventh.eligible(NOW + SECONDS_PER_DAY),
        "the seventh day shows it"
    );
}

#[gpui::test]
fn not_now_snoozes_thirty_days(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, UP_TO_DATE);
    transport.push_response(Duration::ZERO, 200, COUNT_12);
    let fixture = card_after_days(cx, &transport, 10, None);
    settle(fixture.cx);
    let card = fixture.card.clone();
    assert!(visible(&card, fixture.cx));

    let saved = fixture
        .cx
        .update(|_, cx| card.update(cx, |card, cx| card.not_now(cx)));
    let saved = finish(saved, fixture.cx);
    assert!(saved.is_ok(), "the snooze is saved: {saved:?}");

    assert!(!visible(&card, fixture.cx), "Not now hides the card");
    let day = SECONDS_PER_DAY;
    assert_eq!(stored(&fixture.store).snoozed_until, Some(NOW + 30 * day));
    fixture
        .cx
        .update(|_, cx| card.update(cx, |card, cx| card.set_now(NOW + 29 * day, cx)));
    assert!(!visible(&card, fixture.cx), "still snoozed after 29 days");
    fixture
        .cx
        .update(|_, cx| card.update(cx, |card, cx| card.set_now(NOW + 30 * day, cx)));
    assert!(visible(&card, fixture.cx), "back after 30 days");
}

#[gpui::test]
fn dont_show_again_is_permanent(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, UP_TO_DATE);
    transport.push_response(Duration::ZERO, 200, COUNT_12);
    let fixture = card_after_days(cx, &transport, 10, None);
    settle(fixture.cx);
    let card = fixture.card.clone();

    let saved = fixture
        .cx
        .update(|_, cx| card.update(cx, |card, cx| card.dont_show_again(cx)));
    let saved = finish(saved, fixture.cx);
    assert!(saved.is_ok(), "the dismissal is saved: {saved:?}");

    assert!(!visible(&card, fixture.cx));
    assert!(stored(&fixture.store).dismissed, "kept in kv");
    let settings = std::fs::read_to_string(fixture.dir.path().join("settings.json"))
        .unwrap_or_else(|error| panic!("settings written: {error}"));
    assert!(
        settings.contains("\"contribute_prompt\": false"),
        "{settings}"
    );

    // Turning the setting back on does not bring a dismissed card back.
    fixture.cx.update(|_, cx| {
        if let Err(error) = SettingsStore::reload(cx, Some(r#"{"contribute_prompt": true}"#)) {
            panic!("settings must parse: {error}");
        }
    });
    let far = NOW + 400 * SECONDS_PER_DAY;
    fixture
        .cx
        .update(|_, cx| card.update(cx, |card, cx| card.set_now(far, cx)));
    assert!(!visible(&card, fixture.cx), "dismissed for good");
}

#[gpui::test]
fn card_hidden_while_update_pill_visible(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(
        Duration::ZERO,
        200,
        r#"[{"tag_name":"v99.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/mhosseinab/pustman/releases/tag/v99.0.0","body":"notes"}]"#,
    );
    let fixture = card_after_days(cx, &transport, 10, None);
    assert!(
        !visible(&fixture.card, fixture.cx),
        "eligible, but it waits for the first check"
    );

    settle(fixture.cx);

    assert!(drawn(fixture.cx, crate::update_pill::UPDATE_PILL_SELECTOR));
    assert!(
        !visible(&fixture.card, fixture.cx),
        "the pill and the card never share a session"
    );
    assert!(
        count_requests(&transport).is_empty(),
        "no count for it either"
    );
    fixture
        .cx
        .executor()
        .advance_clock(Duration::from_secs(60 * 60));
    fixture.cx.run_until_parked();
    assert!(
        !visible(&fixture.card, fixture.cx),
        "hidden for the rest of the session"
    );
}

#[gpui::test]
fn count_failure_shows_card_without_number(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, UP_TO_DATE);
    transport.push_response(Duration::ZERO, 403, r#"{"message":"rate limited"}"#);
    let fixture = card_after_days(cx, &transport, 10, None);
    settle(fixture.cx);

    assert_eq!(count_requests(&transport).len(), 1, "one count request");
    assert!(visible(&fixture.card, fixture.cx));
    assert_eq!(
        fixture.cx.read(|cx| fixture.card.read(cx).count_line()),
        None
    );
    let state = stored(&fixture.store);
    assert_eq!(state.count_checked_at, Some(NOW), "not retried within 24 h");
    assert!(!state.count_due(NOW + SECONDS_PER_DAY - 1));
    assert!(state.count_due(NOW + SECONDS_PER_DAY));
}

#[gpui::test]
fn setting_off_hides_card(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let fixture = card_after_days(cx, &transport, 10, Some(r#"{"contribute_prompt": false}"#));
    settle(fixture.cx);

    assert!(!visible(&fixture.card, fixture.cx));
    assert!(!drawn(fixture.cx, CONTRIBUTE_CARD_SELECTOR));
    assert!(count_requests(&transport).is_empty(), "no count while off");
}

#[gpui::test]
fn help_contribute_opens_guide(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let fixture = card_after_days(cx, &transport, 0, None);

    fixture
        .cx
        .update(|window, cx| window.dispatch_action(Box::new(OpenContribute), cx));
    fixture.cx.run_until_parked();

    assert_eq!(
        fixture.cx.opened_url().as_deref(),
        Some(CONTRIBUTE_GUIDE_URL)
    );
}

#[gpui::test]
fn card_and_count_line_drawn_in_welcome_after_ten_days(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, UP_TO_DATE);
    transport.push_response(Duration::ZERO, 200, COUNT_12);
    let fixture = card_after_days(cx, &transport, 10, None);
    settle(fixture.cx);

    assert!(
        drawn(fixture.cx, CONTRIBUTE_CARD_SELECTOR),
        "the card is drawn"
    );
    assert!(
        drawn(fixture.cx, CONTRIBUTE_COUNT_SELECTOR),
        "the count is drawn"
    );
    assert_eq!(
        fixture.cx.read(|cx| fixture.card.read(cx).count_line()),
        Some("12 issues tagged help wanted".to_string())
    );
    assert_eq!(stored(&fixture.store).help_wanted_count, Some(12));
}

#[gpui::test]
fn second_launch_on_the_same_day_does_not_count_again(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let today = ContributeState {
        days_used: 10,
        last_day: Some(NOW / SECONDS_PER_DAY),
        ..ContributeState::default()
    };
    let fixture = card_with_state(cx, &transport, today, None);

    assert_eq!(
        stored(&fixture.store).days_used,
        10,
        "today was counted already"
    );
    assert_eq!(
        fixture
            .cx
            .read(|cx| fixture.card.read(cx).state().map(|state| state.days_used)),
        Some(10)
    );
}

#[gpui::test]
fn count_checked_within_a_day_is_not_fetched_after_restart(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, UP_TO_DATE);
    let earlier = ContributeState {
        days_used: 10,
        last_day: Some(NOW / SECONDS_PER_DAY - 1),
        help_wanted_count: Some(12),
        count_checked_at: Some(NOW - SECONDS_PER_DAY + 60),
        ..ContributeState::default()
    };
    let fixture = card_with_state(cx, &transport, earlier, None);
    settle(fixture.cx);

    assert!(visible(&fixture.card, fixture.cx));
    assert!(
        count_requests(&transport).is_empty(),
        "the stored count is fresh"
    );
    assert_eq!(
        fixture.cx.read(|cx| fixture.card.read(cx).count_line()),
        Some("12 issues tagged help wanted".to_string())
    );
}

#[gpui::test]
fn count_is_fetched_again_after_a_day_in_a_long_session(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, UP_TO_DATE);
    transport.push_response(Duration::ZERO, 200, COUNT_12);
    transport.push_response(
        Duration::ZERO,
        200,
        r#"{"total_count":13,"incomplete_results":false,"items":[]}"#,
    );
    let fixture = card_after_days(cx, &transport, 10, None);
    settle(fixture.cx);
    let card = fixture.card.clone();

    fixture
        .cx
        .update(|_, cx| card.update(cx, |card, cx| card.set_now(NOW + SECONDS_PER_DAY - 1, cx)));
    fixture.cx.run_until_parked();
    assert_eq!(count_requests(&transport).len(), 1, "at most once a day");

    fixture
        .cx
        .update(|_, cx| card.update(cx, |card, cx| card.set_now(NOW + SECONDS_PER_DAY, cx)));
    fixture.cx.run_until_parked();
    assert_eq!(count_requests(&transport).len(), 2, "due again after a day");
    assert_eq!(stored(&fixture.store).help_wanted_count, Some(13));
}

#[gpui::test]
fn count_request_carries_only_allowlisted_headers(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, UP_TO_DATE);
    transport.push_response(Duration::ZERO, 200, COUNT_12);
    let fixture = card_after_days(cx, &transport, 10, None);
    settle(fixture.cx);

    let requests = count_requests(&transport);
    let [request] = requests.as_slice() else {
        panic!("one count request, got {}", requests.len());
    };
    assert!(request.settings.disable_cookie_jar);
    let mut headers: Vec<(String, String)> = request
        .headers
        .iter()
        .map(|header| (header.name.to_ascii_lowercase(), header.value.clone()))
        .collect();
    headers.sort();
    assert_eq!(
        headers,
        vec![
            ("accept".into(), "application/vnd.github+json".into()),
            ("user-agent".into(), "Pustman".into()),
        ]
    );
}

#[gpui::test]
fn update_checks_off_means_no_count_request(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let fixture = card_after_days(cx, &transport, 10, Some(r#"{"updates": {"check": false}}"#));
    settle(fixture.cx);

    assert!(
        visible(&fixture.card, fixture.cx),
        "with checks off the card need not wait"
    );
    assert!(transport.requests().is_empty(), "no GitHub traffic at all");
    assert_eq!(
        fixture.cx.read(|cx| fixture.card.read(cx).count_line()),
        None
    );
}

#[gpui::test]
fn card_waits_for_the_first_check_to_settle(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, UP_TO_DATE);
    transport.push_response(Duration::ZERO, 200, COUNT_12);
    let fixture = card_after_days(cx, &transport, 10, None);

    assert!(!visible(&fixture.card, fixture.cx), "not before the check");
    assert!(!drawn(fixture.cx, CONTRIBUTE_CARD_SELECTOR));
    assert!(transport.requests().is_empty(), "nothing fetched yet");

    settle(fixture.cx);
    assert!(visible(&fixture.card, fixture.cx), "shown once it settled");
    assert_eq!(count_requests(&transport).len(), 1);
}
