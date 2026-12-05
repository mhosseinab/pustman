//! Each History row starts with its request-type badge (the human's "there is no
//! request type indicator in history list"): an HTTP send's method, a GraphQL send's
//! `GQL` — named in full for assistive tech — in the one fixed column the collections
//! tree draws too, before the target and never over it.

use std::sync::{Arc, Mutex};

use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext};
use serde_json::json;
use storage::{HistoryEntry, LocalStore};
use time::OffsetDateTime;
use ui::test_support::{draw_window, init_test};
use ui::{REQUEST_KIND_COLUMN_PX, px_to_rems};

use super::{HistoryList, HistoryRow, kind_debug_selector, row_kind, target_debug_selector};

const WORKSPACE: &str = "workspace-under-test";

fn record(store: &Arc<Mutex<LocalStore>>, protocol: &str, method: &str, target: &str) {
    let entry = HistoryEntry {
        id: None,
        workspace_id: WORKSPACE.to_owned(),
        created_at: OffsetDateTime::now_utc(),
        protocol: protocol.to_owned(),
        method: method.to_owned(),
        target: target.to_owned(),
        status: Some(200),
        duration_ms: Some(80),
        request_json: json!({ "method": method, "url": target }),
        response_summary_json: None,
        response_body_prefix: None,
    };
    store
        .lock()
        .expect("the lock is free")
        .history()
        .insert(&entry)
        .expect("the entry stores");
}

fn bounds_of(cx: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
    let leaked: &'static str = selector.leak();
    cx.debug_bounds(leaked)
        .unwrap_or_else(|| panic!("{leaked} renders"))
}

#[gpui::test]
fn test_get_post_and_graphql_rows_show_their_badge_in_one_column(cx: &mut TestAppContext) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    record(&store, "http", "GET", "https://api.test/users");
    record(&store, "http", "POST", "https://api.test/users");
    record(&store, "graphql", "POST", "https://api.test/graphql");
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (panel, cx) =
        cx.add_window_view(|window, cx| HistoryList::new(store, WORKSPACE, window, cx));
    draw_window(cx);
    cx.run_until_parked();
    draw_window(cx);

    let entries: Vec<HistoryEntry> = cx.read(|cx| {
        panel
            .read(cx)
            .rows()
            .iter()
            .filter_map(|row| match row {
                HistoryRow::Entry(entry) => Some((**entry).clone()),
                HistoryRow::Day { .. } => None,
            })
            .collect()
    });
    assert_eq!(entries.len(), 3, "every recorded send is a row");

    let mut labels: Vec<(String, String)> = entries
        .iter()
        .map(|entry| {
            let kind = row_kind(entry);
            (
                kind.label().to_string(),
                kind.accessible_label().to_string(),
            )
        })
        .collect();
    labels.sort();
    assert_eq!(
        labels,
        vec![
            ("GET".to_owned(), "GET request".to_owned()),
            ("GQL".to_owned(), "GraphQL request".to_owned()),
            ("POST".to_owned(), "POST request".to_owned()),
        ],
        "a GraphQL send (sent as POST) is badged GQL, not POST"
    );

    let column =
        cx.update(|window, _| px_to_rems(REQUEST_KIND_COLUMN_PX).to_pixels(window.rem_size()));
    let mut lefts = Vec::new();
    for (index, entry) in panel_rows_with_index(&entries) {
        let badge = bounds_of(cx, kind_debug_selector(entry.id, index));
        let target = bounds_of(cx, target_debug_selector(entry.id, index));
        assert_eq!(
            badge.size.width, column,
            "every badge is the shared column the collections tree draws"
        );
        assert!(
            badge.right() <= target.left(),
            "the badge ({badge:?}) ends before the target ({target:?}) starts"
        );
        lefts.push((badge.left(), target.left()));
    }
    lefts.dedup();
    assert_eq!(lefts.len(), 1, "badges and targets line up down the list");
}

/// The entries with the list index each is drawn at (one day header first: every
/// fixture row is recorded today).
fn panel_rows_with_index(entries: &[HistoryEntry]) -> impl Iterator<Item = (usize, &HistoryEntry)> {
    entries
        .iter()
        .enumerate()
        .map(|(position, entry)| (position + 1, entry))
}
