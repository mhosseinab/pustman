use std::time::Duration;

use super::{format_duration_short, format_size_short};

#[test]
fn test_short_durations_keep_one_decimal_of_a_second() {
    assert_eq!(format_duration_short(Duration::from_millis(1234)), "1.2 s");
    assert_eq!(format_duration_short(Duration::from_millis(184)), "184 ms");
    assert_eq!(format_duration_short(Duration::from_secs(65)), "1 m 05 s");
}

#[test]
fn test_short_sizes_keep_one_decimal() {
    assert_eq!(format_size_short(1432), "1.4 KB");
    assert_eq!(format_size_short(244), "244 B");
    assert_eq!(format_size_short(3 * 1024 * 1024), "3.0 MB");
}
