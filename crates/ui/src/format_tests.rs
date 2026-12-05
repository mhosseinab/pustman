//! The shared formatter pair's shapes: one duration form and one size form, pinned
//! so every pane that calls them shows the same measurement in the same text.

use std::time::Duration;

use super::{format_duration, format_size};

#[test]
fn durations_show_milliseconds_then_seconds_then_minutes() {
    assert_eq!(
        format_duration(Duration::from_millis(184)),
        "184 ms",
        "milliseconds under a second"
    );
    assert_eq!(
        format_duration(Duration::from_millis(1234)),
        "1.2 s",
        "seconds above one, one decimal (board 21:4498)"
    );
    assert_eq!(
        format_duration(Duration::from_secs(65)),
        "1 m 05 s",
        "minutes and seconds past a minute"
    );
}

#[test]
fn sizes_show_1024_based_units() {
    assert_eq!(format_size(244), "244 B", "bytes as themselves");
    assert_eq!(
        format_size(1536),
        "1.5 KB",
        "one decimal above a byte (board 20:6509)"
    );
    assert_eq!(
        format_size(3 * 1024 * 1024),
        "3.0 MB",
        "megabytes as megabytes"
    );
    assert_eq!(
        format_size(2 * 1024 * 1024 * 1024),
        "2.0 GB",
        "gigabytes as gigabytes"
    );
}
