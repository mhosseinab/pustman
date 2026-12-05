//! The expanded problems strip keeps five whole rows in the default 1280×800 window,
//! with a scrollbar once there are more.

use gpui::{TestAppContext, px};

use super::{
    PROBLEMS_LIST_SELECTOR, PROBLEMS_SCROLLBAR_SELECTOR, PROBLEMS_TOGGLE_SELECTOR,
    QUERY_DIAGNOSTICS_SELECTOR,
};
use crate::graphql_redesign_test_support::{
    bounds_of, click, countries_request, open_with_schema, painted, settle_validation,
};

fn unknown_fields(count: usize) -> String {
    let fields: Vec<String> = (0..count).map(|index| format!("missing{index}")).collect();
    format!("{{ countries {{ {} }} }}", fields.join(" "))
}

#[gpui::test]
fn test_the_expanded_strip_shows_five_whole_rows_at_1280_by_800(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request(&unknown_fields(5), "{}"));
    editor.update(cx, |editor, cx| editor.schedule_validation(cx));
    settle_validation(cx);
    click(cx, PROBLEMS_TOGGLE_SELECTOR.to_string());

    let list = bounds_of(cx, PROBLEMS_LIST_SELECTOR.to_string());
    assert!(
        (list.size.height - px(5. * 22.)).abs() < px(0.5),
        "five 22 px rows show ({:?})",
        list.size.height
    );
    let strip = bounds_of(cx, QUERY_DIAGNOSTICS_SELECTOR.to_string());
    for index in 0..5 {
        let row = bounds_of(cx, format!("graphql-diagnostic-row-{index}"));
        assert!(
            row.bottom() <= strip.bottom() + px(0.5) && row.size.height >= px(21.5),
            "row {index} is drawn whole inside the strip ({row:?} in {strip:?})"
        );
    }
    assert!(
        !painted(cx, PROBLEMS_SCROLLBAR_SELECTOR),
        "five problems need no scrollbar"
    );
}

#[gpui::test]
fn test_more_than_five_problems_scroll_with_a_scrollbar(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request(&unknown_fields(12), "{}"));
    editor.update(cx, |editor, cx| editor.schedule_validation(cx));
    settle_validation(cx);
    click(cx, PROBLEMS_TOGGLE_SELECTOR.to_string());

    let list = bounds_of(cx, PROBLEMS_LIST_SELECTOR.to_string());
    assert!(
        (list.size.height - px(5. * 22.)).abs() < px(0.5),
        "the list stays at five rows ({:?})",
        list.size.height
    );
    assert!(
        painted(cx, PROBLEMS_SCROLLBAR_SELECTOR),
        "a scrollbar shows"
    );
}
