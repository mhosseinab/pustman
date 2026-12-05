//! The status line's size reads in the short form board 20:6509 draws ("1.4 KB").

use super::format_size;

#[test]
fn test_status_line_size_keeps_one_decimal_above_a_byte() {
    assert_eq!(format_size(Some(1434)), "1.4 KB");
    assert_eq!(format_size(Some(244)), "244 B");
}
