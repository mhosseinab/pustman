//! An edit that replaces nothing with nothing (a platform input method committing an
//! empty string) leaves every span exactly where it was, even at a span's boundary.

use std::ops::Range;

use gpui::HighlightStyle;

use super::HighlightSet;

fn ranges_of(highlights: &HighlightSet) -> Vec<Range<usize>> {
    highlights
        .spans()
        .iter()
        .map(|(range, _)| range.clone())
        .collect()
}

#[test]
fn a_zero_length_insert_at_a_highlights_end_leaves_it_unchanged() {
    let mut highlights = HighlightSet::default();
    highlights.set(vec![(3..5, HighlightStyle::default())], "abcdef");

    highlights.shift_for_edit(&(5..5), 0, "abcdef");

    assert_eq!(ranges_of(&highlights), vec![3..5]);
}

#[test]
fn a_zero_length_insert_at_a_highlights_start_leaves_it_unchanged() {
    let mut highlights = HighlightSet::default();
    highlights.set(vec![(3..5, HighlightStyle::default())], "abcdef");

    highlights.shift_for_edit(&(3..3), 0, "abcdef");

    assert_eq!(ranges_of(&highlights), vec![3..5]);
}

#[test]
fn a_zero_length_insert_at_the_end_of_a_highlight_ending_the_text_keeps_it() {
    let mut highlights = HighlightSet::default();
    highlights.set(vec![(4..6, HighlightStyle::default())], "abcdef");

    highlights.shift_for_edit(&(6..6), 0, "abcdef");

    assert_eq!(ranges_of(&highlights), vec![4..6]);
}
