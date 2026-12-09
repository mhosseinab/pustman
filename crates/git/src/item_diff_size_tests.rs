//! A side too large or binary is not text-diffed: the diff says why and holds no lines.

use std::path::PathBuf;

use api_model::SecretValues;

use crate::item_diff::{DiffContent, MAX_DIFF_BYTES, diff_sides};

fn skipped_reason(old: &[u8], new: &[u8]) -> Option<String> {
    let diff = diff_sides(
        PathBuf::from("collections/users/get-user.json"),
        Some(old),
        Some(new),
        &SecretValues::default(),
    );
    match diff.content {
        DiffContent::Raw { lines, error } if lines.is_empty() => Some(error),
        _ => None,
    }
}

#[test]
fn a_side_larger_than_the_cap_is_not_diffed() {
    let large = vec![b'a'; MAX_DIFF_BYTES + 1];
    assert_eq!(
        skipped_reason(b"{}", &large).as_deref(),
        Some("the file is larger than 1 MB")
    );
}

#[test]
fn a_binary_side_is_not_diffed() {
    assert_eq!(
        skipped_reason(b"{}", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").as_deref(),
        Some("the file is binary")
    );
}

#[test]
fn an_ordinary_unparsable_file_still_gets_its_raw_line_diff() {
    assert_eq!(skipped_reason(b"not json\n", b"still not json\n"), None);
}
