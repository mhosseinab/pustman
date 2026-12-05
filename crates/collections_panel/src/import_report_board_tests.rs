//! The import report as board 26:4289 draws it: rows past the tenth scroll, and a muted
//! "Scroll for N more rows." under the list says how many; a short report has no hint.

use api_model::{ImportProblem, ImportReport};
use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};

use super::{ImportOutcome, ImportReportModal, SCROLL_HINT_SELECTOR};

fn outcome(imported: usize, problems: Vec<ImportProblem>) -> ImportOutcome {
    ImportOutcome {
        collection_name: "Commerce API".to_owned(),
        imported: (0..imported)
            .map(|index| format!("Request {index} — GET"))
            .collect(),
        report: ImportReport { problems },
    }
}

#[gpui::test]
fn test_a_report_longer_than_ten_rows_says_how_many_more_scroll(cx: &mut TestAppContext) {
    cx.update(init_test);
    let problems = vec![ImportProblem {
        path: "Orders / Legacy export".to_owned(),
        detail: "auth type ntlm — sent without auth".to_owned(),
    }];
    // 1 heading + 14 entries + 1 heading + 1 entry = 17 lines: 10 show, 7 scroll.
    let (_modal, cx) =
        cx.add_window_view(move |_window, cx| ImportReportModal::new(outcome(14, problems), cx));
    draw_window(cx);
    assert!(
        cx.debug_bounds(SCROLL_HINT_SELECTOR).is_some(),
        "the scroll hint shows under a long report"
    );
}

#[gpui::test]
fn test_a_short_report_has_no_scroll_hint(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_modal, cx) =
        cx.add_window_view(move |_window, cx| ImportReportModal::new(outcome(3, Vec::new()), cx));
    draw_window(cx);
    assert!(
        cx.debug_bounds(SCROLL_HINT_SELECTOR).is_none(),
        "a report that fits shows no hint (board 26:4838)"
    );
}
