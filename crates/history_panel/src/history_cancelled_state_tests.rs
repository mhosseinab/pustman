//! A row recorded with the older `"cancelled"` error kind still reads as a cancel.

use serde_json::json;
use storage::HistoryEntry;
use time::OffsetDateTime;

use super::{EntryState, entry_state, entry_summary};

fn entry_with_summary(summary: serde_json::Value) -> HistoryEntry {
    HistoryEntry {
        id: None,
        workspace_id: "workspace-under-test".to_owned(),
        created_at: OffsetDateTime::UNIX_EPOCH,
        protocol: "http".to_owned(),
        method: "GET".to_owned(),
        target: "https://api.test/users".to_owned(),
        status: None,
        duration_ms: None,
        request_json: json!({ "method": "GET", "url": "https://api.test/users" }),
        response_summary_json: Some(summary),
        response_body_prefix: None,
    }
}

#[test]
fn a_row_recorded_with_the_cancelled_error_kind_reads_as_cancelled_not_failed() {
    let entry = entry_with_summary(json!({ "error": "cancelled" }));
    assert_eq!(entry_state(&entry), Some(EntryState::Cancelled));
    assert_eq!(entry_summary(&entry), "Cancelled");
}

#[test]
fn a_row_with_any_other_error_kind_still_reads_as_failed() {
    let entry = entry_with_summary(json!({ "error": "timeout" }));
    assert_eq!(entry_state(&entry), Some(EntryState::Failed));
}
