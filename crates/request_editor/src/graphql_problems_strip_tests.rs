//! The problems strip of Figma 110:8333: a fixed-height list, the 200 cap, F8 and the
//! jump to a problem.

use gpui::{Focusable, Modifiers, TestAppContext, px};
use http_engine::FakeTransport;

use super::{MAX_PROBLEMS, PROBLEMS_LIST_SELECTOR, PROBLEMS_TOGGLE_SELECTOR};
use crate::graphql_redesign_test_support::{
    bounds_of, click, countries_request, open_request, open_with_schema, press, settle,
    settle_validation,
};

/// A one-line query asking Countries for `count` fields it does not have.
fn unknown_fields(count: usize) -> String {
    let fields: Vec<String> = (0..count).map(|index| format!("missing{index}")).collect();
    format!("{{ countries {{ {} }} }}", fields.join(" "))
}

fn caret(
    editor: &gpui::Entity<crate::graphql_editor::GraphQlEditor>,
    cx: &mut gpui::VisualTestContext,
) -> usize {
    editor.read_with(cx, |editor, cx| {
        editor.query_input().read(cx).selected_range().start
    })
}

fn problem_start(
    editor: &gpui::Entity<crate::graphql_editor::GraphQlEditor>,
    cx: &mut gpui::VisualTestContext,
    index: usize,
) -> usize {
    editor.read_with(cx, |editor, _| {
        editor
            .query_diagnostics()
            .get(index)
            .map(|item| item.range.start)
            .expect("the problem exists")
    })
}

#[gpui::test]
fn test_a_150_problem_paste_keeps_the_strip_at_five_rows_and_f8_steps(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("{ countries { code } }", ""));
    // Tall enough for the strip's five rows; a shorter pane shrinks it (below).
    cx.simulate_resize(gpui::size(px(1280.), px(1400.)));
    let pasted = unknown_fields(150);
    editor.update_in(cx, |editor, window, cx| {
        editor
            .query_input()
            .clone()
            .update(cx, |area, cx| area.replace_all(&pasted, window, cx))
    });
    settle_validation(cx);

    let summary = editor.read_with(cx, |editor, _| editor.problem_summary());
    assert_eq!(summary, "150 problems");
    let collapsed = bounds_of(cx, super::QUERY_DIAGNOSTICS_SELECTOR.to_string());
    assert!(
        collapsed.size.height <= px(28.),
        "folded, the strip is one line ({:?})",
        collapsed.size.height
    );

    click(cx, PROBLEMS_TOGGLE_SELECTOR.to_string());
    assert!(editor.read_with(cx, |editor, _| editor.problems_expanded()));
    let list = bounds_of(cx, PROBLEMS_LIST_SELECTOR.to_string());
    assert!(
        list.size.height <= px(5. * 22. + 0.5),
        "at most five 22 px rows show ({:?})",
        list.size.height
    );
    let strip = bounds_of(cx, super::QUERY_DIAGNOSTICS_SELECTOR.to_string());
    assert!(
        strip.size.height <= px(26. + 5. * 22. + 4.),
        "the strip keeps a fixed height ({:?})",
        strip.size.height
    );

    let focus = editor.read_with(cx, |editor, cx| {
        editor.query_input().read(cx).focus_handle(cx)
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    press(cx, "f8");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.current_problem()),
        Some(0)
    );
    assert_eq!(caret(&editor, cx), problem_start(&editor, cx, 0));
    press(cx, "f8");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.current_problem()),
        Some(1)
    );
    assert_eq!(caret(&editor, cx), problem_start(&editor, cx, 1));
    press(cx, "shift-f8");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.current_problem()),
        Some(0)
    );

    let row = bounds_of(cx, String::from("graphql-diagnostic-row-3"));
    cx.simulate_click(row.center(), Modifiers::none());
    settle(cx);
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.current_problem()),
        Some(3)
    );
    assert_eq!(
        caret(&editor, cx),
        problem_start(&editor, cx, 3),
        "clicking a row puts the caret on its problem"
    );
}

#[gpui::test]
fn test_more_than_200_problems_read_200_plus(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request(&unknown_fields(250), ""));
    editor.update(cx, |editor, cx| editor.schedule_validation(cx));
    settle_validation(cx);
    let (summary, count) = editor.read_with(cx, |editor, _| {
        (editor.problem_summary(), editor.query_diagnostics().len())
    });
    assert_eq!(summary, "200+ problems");
    assert_eq!(count, MAX_PROBLEMS, "the collection stops at the cap");
}

#[gpui::test]
fn test_a_syntax_error_pauses_schema_checks(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("{ countries { nope ", ""));
    editor.update(cx, |editor, cx| editor.schedule_validation(cx));
    settle_validation(cx);
    let (count, paused) = editor.read_with(cx, |editor, _| {
        (
            editor.query_diagnostics().len(),
            editor.schema_checks_paused(),
        )
    });
    assert_eq!(count, 1, "only the syntax error is listed");
    assert!(paused, "the schema checks wait for the syntax");
}

#[gpui::test]
fn test_after_a_failed_fetch_only_the_syntax_is_checked(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 500, "boom");
    let (editor, cx) = open_request(
        cx,
        &transport,
        countries_request("{ countries { nope } }", ""),
    );
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    settle(cx);
    editor.update(cx, |editor, cx| editor.schedule_validation(cx));
    settle_validation(cx);
    assert!(
        editor.read_with(cx, |editor, _| editor.query_diagnostics().is_empty()),
        "without a schema an unknown field is not a problem"
    );

    editor.update_in(cx, |editor, window, cx| {
        editor.query_input().clone().update(cx, |area, cx| {
            area.replace_all("{ countries { nope ", window, cx)
        })
    });
    settle_validation(cx);
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.query_diagnostics().len()),
        1,
        "the syntax error is"
    );
}
