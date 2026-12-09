//! The truncation banner names the raw buffer's capacity as a round size.

use super::buffer_size_text;

#[test]
fn test_the_raw_buffer_capacity_reads_as_a_whole_number_of_megabytes() {
    assert_eq!(buffer_size_text(1024 * 1024), "1 MB");
    assert_eq!(buffer_size_text(4 * 1024 * 1024), "4 MB");
    assert_eq!(buffer_size_text(1536 * 1024), "1.5 MB");
}
