//! A protocol session's row names whether it is still open ("Connected") or was
//! left open by a previous run ("Interrupted"); a finished session shows no state word.

use serde_json::json;
use storage::HistoryEntry;
use time::OffsetDateTime;

use super::{EntryState, entry_state, entry_summary};

fn session_entry(ended: &str) -> HistoryEntry {
    HistoryEntry {
        id: Some(1),
        workspace_id: "workspace-1".to_owned(),
        created_at: OffsetDateTime::from_unix_timestamp(0)
            .unwrap_or_else(|error| panic!("the epoch is a valid timestamp: {error}")),
        protocol: "websocket".to_owned(),
        method: "GET".to_owned(),
        target: "wss://echo.test/".to_owned(),
        status: None,
        duration_ms: Some(1500),
        request_json: json!({}),
        response_summary_json: Some(json!({ "session": { "sent_messages": 2, "ended": ended } })),
        response_body_prefix: None,
    }
}

#[test]
fn test_open_session_row_reads_connected() {
    let entry = session_entry("open");
    assert_eq!(entry_state(&entry), Some(EntryState::Connected));
    assert_eq!(entry_summary(&entry), "Connected · 1.5 s");
}

#[test]
fn test_session_left_open_by_a_previous_run_reads_interrupted() {
    let entry = session_entry("interrupted");
    assert_eq!(entry_state(&entry), Some(EntryState::Interrupted));
    assert_eq!(entry_summary(&entry), "Interrupted · 1.5 s");
}

#[test]
fn test_finished_session_row_names_no_state() {
    assert_eq!(entry_state(&session_entry("client")), None);
}
