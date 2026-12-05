//! The approved fill-in for board 24:1224: a query's matched characters are drawn
//! semibold in `text_accent`, and nothing is highlighted while the query is empty.

use gpui::{FontWeight, TestAppContext};
use ui::prelude::*;
use ui::test_support::init_test;

use super::match_highlights;

#[gpui::test]
fn test_matched_characters_are_semibold_text_accent(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        let matches = crate::fuzzy::rank("send", ["Request: Send"]);
        let positions = &matches.first().expect("the query matches").positions;
        let highlights = match_highlights("Request: Send", positions, cx);
        let ranges: Vec<_> = highlights.iter().map(|(range, _)| range.clone()).collect();
        assert_eq!(ranges, vec![9..10, 10..11, 11..12, 12..13]);
        for (_, style) in &highlights {
            assert_eq!(style.color, Some(cx.theme().colors().text_accent));
            assert_eq!(style.font_weight, Some(FontWeight::SEMIBOLD));
        }
    });
}

#[gpui::test]
fn test_an_empty_query_highlights_nothing(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| assert!(match_highlights("Request: Send", &[], cx).is_empty()));
}

#[gpui::test]
fn test_highlights_use_byte_ranges_for_multibyte_names(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        let ranges: Vec<_> = match_highlights("Café: Öffnen", &[3, 6], cx)
            .into_iter()
            .map(|(range, _)| range)
            .collect();
        assert_eq!(ranges, vec![3..5, 7..9]);
    });
}
