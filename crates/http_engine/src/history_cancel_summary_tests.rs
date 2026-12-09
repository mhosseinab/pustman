//! A cancelled send stores one summary shape whichever path recorded it.

use serde_json::json;

use super::{cancelled_summary, error_summary};
use crate::{PipelineError, TransportError};

#[test]
fn a_send_whose_transport_reports_the_cancel_is_recorded_as_cancelled_not_failed() {
    let summary = error_summary(&PipelineError::Transport(TransportError::Cancelled));
    assert_eq!(
        summary,
        cancelled_summary(),
        "the error path stores the same marker the cancel hook does"
    );
    assert_eq!(summary, json!({ "cancelled": true }));
}

#[test]
fn a_send_that_failed_any_other_way_still_stores_its_error_kind() {
    let summary = error_summary(&PipelineError::Transport(TransportError::Timeout {
        after: std::time::Duration::from_secs(1),
    }));
    assert_eq!(summary, json!({ "error": "timeout" }));
}
