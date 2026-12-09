//! The delete controls from the keyboard: an unselected row's delete button is faded
//! until hovered, yet it is still one of the window's tab stops and the keyboard can
//! press it; and the delete binding with no row selected deletes nothing.

use std::sync::{Arc, Mutex};

use gpui::{
    AppContext, Entity, FocusHandle, Focusable, Modifiers, MouseButton, MouseDownEvent,
    TestAppContext, VisualTestContext,
};
use serde_json::json;
use storage::{HistoryEntry, LocalStore};
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{HistoryList, delete_button_selector};

const WORKSPACE: &str = "workspace-under-test";

const DELETE_KEYSTROKE: &str = if cfg!(target_os = "macos") {
    "cmd-backspace"
} else {
    "shift-delete"
};

fn timestamp(hour: u8) -> OffsetDateTime {
    let day = Date::from_calendar_date(2026, Month::November, 18).expect("a real calendar date");
    PrimitiveDateTime::new(
        day,
        Time::from_hms(hour, 0, 0).expect("a whole hour is a valid time"),
    )
    .assume_utc()
}

fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn record(store: &Arc<Mutex<LocalStore>>, target: &str, created_at: OffsetDateTime) -> i64 {
    let entry = HistoryEntry {
        id: None,
        workspace_id: WORKSPACE.to_owned(),
        created_at,
        protocol: "http".to_owned(),
        method: "GET".to_owned(),
        target: target.to_owned(),
        status: Some(200),
        duration_ms: Some(142),
        request_json: json!({ "method": "GET", "url": target }),
        response_summary_json: None,
        response_body_prefix: None,
    };
    store
        .lock()
        .expect("the lock is free")
        .history()
        .insert(&entry)
        .expect("the entry stores")
}

fn open_history_panel(
    store: Arc<Mutex<LocalStore>>,
    cx: &mut TestAppContext,
) -> (Entity<HistoryList>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| {
        let panel = cx.new(|cx| HistoryList::new(Arc::clone(&store), WORKSPACE, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
        });
        panel
    });
    draw_window(cx);
    cx.run_until_parked();
    draw_window(cx);
    (panel, cx)
}

fn stored_ids(store: &Arc<Mutex<LocalStore>>) -> Vec<i64> {
    store
        .lock()
        .expect("the lock is free")
        .history()
        .search(WORKSPACE, "")
        .expect("the read succeeds")
        .into_iter()
        .map(|entry| entry.id.expect("a stored entry carries its id"))
        .collect()
}

fn focus_panel(panel: &Entity<HistoryList>, cx: &mut VisualTestContext) {
    let focus_handle = cx.read(|cx| panel.read_with(cx, |panel, cx| panel.focus_handle(cx)));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);
}

/// The delete button's own focus handle: a mouse press focuses the focusable button (no
/// release, so no click), and the window reports what it focused.
fn delete_button_focus(
    entry_id: i64,
    panel: &Entity<HistoryList>,
    cx: &mut VisualTestContext,
) -> FocusHandle {
    let selector: &'static str = Box::leak(delete_button_selector(entry_id).into_boxed_str());
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"))
        .center();
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: center,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    });
    let handle = cx
        .update(|window, cx| window.focused(cx))
        .expect("pressing the delete button focuses it");
    focus_panel(panel, cx);
    handle
}

#[gpui::test]
fn test_the_tab_order_reaches_an_unselected_rows_faded_delete_button(cx: &mut TestAppContext) {
    let store = open_store();
    let older = record(&store, "https://api.test/users", timestamp(10));
    let newer = record(&store, "https://api.test/login", timestamp(11));
    let (panel, cx) = open_history_panel(Arc::clone(&store), cx);
    assert_eq!(
        cx.read(|cx| panel.read(cx).selected_entry_id),
        None,
        "no row is selected, so every delete button is faded"
    );

    let button = delete_button_focus(older, &panel, cx);
    let mut reached = false;
    for _ in 0..12 {
        cx.update(|window, cx| window.focus_next(cx));
        draw_window(cx);
        if cx.update(|window, _| button.is_focused(window)) {
            reached = true;
            break;
        }
    }
    assert!(
        reached,
        "walking the tab stops from the search box reaches the faded delete button"
    );

    press_key(cx, "space");
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        stored_ids(&store),
        vec![newer],
        "the keyboard presses the faded button, deleting exactly its row"
    );
}

#[gpui::test]
fn test_enter_on_a_focused_delete_button_deletes_its_row(cx: &mut TestAppContext) {
    let store = open_store();
    let older = record(&store, "https://api.test/users", timestamp(10));
    let newer = record(&store, "https://api.test/login", timestamp(11));
    let (panel, cx) = open_history_panel(Arc::clone(&store), cx);

    let button = delete_button_focus(older, &panel, cx);
    cx.update(|window, cx| window.focus(&button, cx));
    draw_window(cx);
    press_key(cx, "enter");
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        stored_ids(&store),
        vec![newer],
        "Enter presses the focused delete button like Space does"
    );
}

#[gpui::test]
fn test_the_delete_binding_with_no_selection_deletes_nothing(cx: &mut TestAppContext) {
    let store = open_store();
    let older = record(&store, "https://api.test/users", timestamp(10));
    let newer = record(&store, "https://api.test/login", timestamp(11));
    let (panel, cx) = open_history_panel(Arc::clone(&store), cx);

    focus_panel(&panel, cx);
    cx.simulate_keystrokes(DELETE_KEYSTROKE);
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        stored_ids(&store),
        vec![newer, older],
        "with no row selected the delete binding removes nothing"
    );
    assert_eq!(cx.read(|cx| panel.read(cx).selected_entry_id), None);
}
