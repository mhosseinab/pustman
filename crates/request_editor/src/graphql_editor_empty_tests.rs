//! The empty query editor of Figma 110:8333: a centred "Start a query", and never a
//! problem.

use gpui::TestAppContext;

use super::QUERY_EMPTY_SELECTOR;
use crate::graphql_diagnostics::QUERY_DIAGNOSTICS_SELECTOR;
use crate::graphql_redesign_test_support::{
    countries_request, open_with_schema, painted, settle_validation,
};

#[gpui::test]
fn test_an_empty_document_shows_the_start_state_and_no_problems(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("", ""));
    settle_validation(cx);

    assert!(
        painted(cx, QUERY_EMPTY_SELECTOR),
        "the empty state is drawn"
    );
    assert!(
        editor.read_with(cx, |editor, _| editor.query_diagnostics().is_empty()),
        "an empty document is not validated"
    );
    assert!(
        !painted(cx, QUERY_DIAGNOSTICS_SELECTOR),
        "no problems strip"
    );

    editor.update_in(cx, |editor, window, cx| {
        editor.query_input().clone().update(cx, |area, cx| {
            area.replace_all("{ countries { code } }", window, cx)
        })
    });
    settle_validation(cx);
    assert!(
        !painted(cx, QUERY_EMPTY_SELECTOR),
        "typing replaces the empty state"
    );

    editor.update_in(cx, |editor, window, cx| {
        editor
            .query_input()
            .clone()
            .update(cx, |area, cx| area.replace_all("", window, cx))
    });
    settle_validation(cx);
    assert!(painted(cx, QUERY_EMPTY_SELECTOR));
    assert!(editor.read_with(cx, |editor, _| editor.query_diagnostics().is_empty()));
}
