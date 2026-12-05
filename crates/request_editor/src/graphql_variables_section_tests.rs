//! The Variables section of Figma 110:8333: a header that folds the JSON editor, its
//! count, and the fold remembered per request.

use gpui::{AppContext, Focusable, TestAppContext};

use super::{GraphQlEditor, VARIABLES_BEAUTIFY_SELECTOR, VARIABLES_TOGGLE_SELECTOR};
use crate::graphql_redesign_test_support::{
    click, countries_request, open_with_schema, painted, press, settle,
};

#[gpui::test]
fn test_the_variables_fold_is_remembered_per_request(cx: &mut TestAppContext) {
    let request = countries_request(
        "query ($code: ID!) { country(code: $code) { name } }",
        "{ \"code\": \"DE\", \"lang\": \"de\" }",
    );
    let (editor, cx) = open_with_schema(cx, request.clone());
    editor.update(cx, |editor, cx| editor.set_variables_open(true, cx));
    settle(cx);
    assert!(editor.read_with(cx, |editor, cx| editor.variables_open(cx)));
    assert!(
        painted(cx, VARIABLES_BEAUTIFY_SELECTOR),
        "open, the section offers Beautify"
    );
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.variables_count),
        Some(2),
        "the badge counts the variables"
    );

    click(cx, VARIABLES_TOGGLE_SELECTOR.to_string());
    assert!(!editor.read_with(cx, |editor, cx| editor.variables_open(cx)));
    assert!(
        !painted(cx, VARIABLES_BEAUTIFY_SELECTOR),
        "folded, only the header shows"
    );
    assert!(painted(cx, VARIABLES_TOGGLE_SELECTOR));

    // The same request opened again comes back folded; another one starts folded.
    let (same, other) = cx.update(|window, cx| {
        let same = cx.new(|cx| GraphQlEditor::new(request.clone(), window, cx));
        let other = cx.new(|cx| {
            GraphQlEditor::new(
                countries_request("{ countries { code } }", "{}"),
                window,
                cx,
            )
        });
        (same, other)
    });
    assert!(!same.read_with(cx, |editor, cx| editor.variables_open(cx)));
    assert!(!other.read_with(cx, |editor, cx| editor.variables_open(cx)));

    // The fold key opens it again.
    let focus = editor.read_with(cx, |editor, cx| {
        editor.query_input().read(cx).focus_handle(cx)
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    press(cx, "secondary-shift-v");
    settle(cx);
    assert!(editor.read_with(cx, |editor, cx| editor.variables_open(cx)));
    assert!(painted(cx, VARIABLES_BEAUTIFY_SELECTOR));
}

#[gpui::test]
fn test_variables_section_starts_folded_on_a_new_request(cx: &mut TestAppContext) {
    let request = countries_request("{ countries { code } }", "{}");
    let (editor, cx) = open_with_schema(cx, request);
    assert!(!editor.read_with(cx, |editor, cx| editor.variables_open(cx)));
    assert!(
        !painted(cx, VARIABLES_BEAUTIFY_SELECTOR),
        "folded, the editor and its Beautify are hidden"
    );
    assert!(
        painted(cx, VARIABLES_TOGGLE_SELECTOR),
        "the header stays painted"
    );
}
