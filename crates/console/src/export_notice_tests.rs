//! A notice's text is exported under its own heading, never as a response.

use api_model::SecretValues;

use super::export_text;
use crate::{ConsoleEntry, ConsoleLevel};

#[test]
fn test_a_notice_is_exported_as_a_notice_not_a_response() {
    let notice = ConsoleEntry {
        level: ConsoleLevel::Warning,
        protocol: "http".to_string(),
        method: None,
        url: "https://api.test/".to_string(),
        status: None,
        time: None,
        size: None,
        raw_request: String::new(),
        raw_response: "Cancelled".to_string(),
    };

    let exported = export_text(&[notice], &SecretValues::new());

    assert!(exported.contains("--- notice ---\nCancelled"), "{exported}");
    assert!(!exported.contains("--- response ---"), "{exported}");
}
