//! Validation errors in the GraphQL query editor.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, Focusable, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use storage::LocalStore;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{QUERY_DIAGNOSTICS_SELECTOR, VALIDATION_DEBOUNCE};
use crate::graphql_editor::GraphQlEditor;
use crate::graphql_schema_bar::install_schema_store;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");
const URL: &str = "https://countries.example.test/graphql";
const UNKNOWN_FIELD: &str = "{ countries { code nope } }";

fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    query: &str,
) -> (Entity<GraphQlEditor>, &'a mut VisualTestContext) {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the store migrates");
    let store = Arc::new(Mutex::new(store));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        install_schema_store(store, cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: URL.to_string(),
        headers: Vec::new(),
        auth: Auth::None,
        query: query.to_string(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

fn fetch_and_settle(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    settle(cx);
}

fn settle(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(VALIDATION_DEBOUNCE + Duration::from_millis(10));
    cx.run_until_parked();
    draw_window(cx);
}

fn underlined(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |editor, cx| {
        let area = editor.query_input().read(cx);
        let text = area.text();
        area.highlights()
            .iter()
            .filter(|(_, style)| style.underline.is_some())
            .filter_map(|(range, _)| text.get(range.clone()).map(str::to_string))
            .collect()
    })
}

#[gpui::test]
fn unknown_field_is_underlined_and_listed(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (editor, cx) = open_editor(cx, &transport, UNKNOWN_FIELD);
    fetch_and_settle(&editor, cx);

    let labels: Vec<String> = editor.read_with(cx, |editor, _| {
        editor
            .query_diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.label())
            .collect()
    });
    assert_eq!(
        labels,
        vec![String::from(
            "Line 1, col 20 — Cannot query field \"nope\" on type \"Country\"."
        )],
        "the unknown field is listed with its line and column"
    );
    assert_eq!(underlined(&editor, cx), vec![String::from("nope")]);
    assert!(
        cx.debug_bounds(QUERY_DIAGNOSTICS_SELECTOR).is_some(),
        "the error rows show under the Query editor"
    );
    let error = cx.update(|_, cx| theme::ActiveTheme::theme(cx).status().error);
    let colour = editor.read_with(cx, |editor, cx| {
        editor
            .query_input()
            .read(cx)
            .highlights()
            .iter()
            .find_map(|(_, style)| style.underline.and_then(|underline| underline.color))
    });
    assert_eq!(colour, Some(error), "the underline wears the error colour");

    let row = cx
        .debug_bounds("graphql-diagnostic-row-0")
        .expect("the row is drawn");
    // The row's button hugs its label at the left of the row.
    let row = gpui::point(row.origin.x + gpui::px(24.), row.center().y);
    cx.simulate_click(row, gpui::Modifiers::none());
    cx.run_until_parked();
    let (caret, focused) = editor.update_in(cx, |editor, window, cx| {
        let area = editor.query_input().read(cx);
        (
            area.selected_range(),
            area.focus_handle(cx).is_focused(window),
        )
    });
    assert_eq!(caret, 19..19, "clicking the row puts the caret on the span");
    assert!(focused, "and focuses the query");
}

#[gpui::test]
fn errors_clear_when_fixed_after_debounce(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (editor, cx) = open_editor(cx, &transport, UNKNOWN_FIELD);
    fetch_and_settle(&editor, cx);
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.query_diagnostics().len()),
        1
    );

    editor.update_in(cx, |editor, window, cx| {
        editor.query_input().clone().update(cx, |area, cx| {
            area.replace_all("{ countries { code name } }", window, cx)
        })
    });
    cx.run_until_parked();
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.query_diagnostics().len()),
        1,
        "nothing is re-validated before the debounce"
    );

    settle(&mut *cx);
    assert!(
        editor.read_with(cx, |editor, _| editor.query_diagnostics().is_empty()),
        "the fixed query has no errors"
    );
    assert!(underlined(&editor, cx).is_empty(), "the underline is gone");
    assert!(cx.debug_bounds(QUERY_DIAGNOSTICS_SELECTOR).is_none());
}

#[gpui::test]
fn send_is_not_blocked_by_validation_errors(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (editor, cx) = open_editor(cx, &transport, UNKNOWN_FIELD);
    fetch_and_settle(&editor, cx);
    assert!(!editor.read_with(cx, |editor, _| editor.query_diagnostics().is_empty()));
    let before = transport.requests().len();

    editor.update(cx, |editor, cx| editor.start_send(cx));
    cx.run_until_parked();

    assert_eq!(
        transport.requests().len(),
        before + 1,
        "the query is sent despite its validation errors"
    );
}

#[gpui::test]
fn no_schema_means_no_validation(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (editor, cx) = open_editor(cx, &transport, UNKNOWN_FIELD);
    settle(cx);
    editor.update_in(cx, |editor, window, cx| {
        editor
            .query_input()
            .clone()
            .update(cx, |area, cx| area.replace_all("{ nonsense", window, cx))
    });
    settle(cx);

    assert!(editor.read_with(cx, |editor, _| editor.schema().is_none()));
    assert!(
        editor.read_with(cx, |editor, _| editor.query_diagnostics().is_empty()),
        "without a schema nothing is validated, not even syntax"
    );
    assert!(underlined(&editor, cx).is_empty());
    assert!(cx.debug_bounds(QUERY_DIAGNOSTICS_SELECTOR).is_none());
}

#[gpui::test]
fn variable_placeholders_are_not_syntax_errors(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (editor, cx) = open_editor(
        cx,
        &transport,
        "query { country(code: {{code}}) { name } countries(filter: { code: { eq: \"{{x}}\" } }) { code } }",
    );
    fetch_and_settle(&editor, cx);
    let labels: Vec<String> = editor.read_with(cx, |editor, _| {
        editor
            .query_diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.label())
            .collect()
    });
    assert!(
        labels.is_empty(),
        "placeholders validate cleanly: {labels:?}"
    );
    assert!(underlined(&editor, cx).is_empty());
}

#[gpui::test]
fn setting_equal_text_keeps_the_underline(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (editor, cx) = open_editor(cx, &transport, UNKNOWN_FIELD);
    fetch_and_settle(&editor, cx);
    assert_eq!(underlined(&editor, cx), vec![String::from("nope")]);

    editor.update_in(cx, |editor, window, cx| {
        editor
            .query_input()
            .clone()
            .update(cx, |area, cx| area.replace_all(UNKNOWN_FIELD, window, cx))
    });
    settle(cx);
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.query_diagnostics().len()),
        1
    );
    assert_eq!(
        underlined(&editor, cx),
        vec![String::from("nope")],
        "the unchanged error keeps its underline"
    );
}

#[gpui::test]
fn jumping_waits_for_fresh_diagnostics_after_an_edit(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (editor, cx) = open_editor(cx, &transport, UNKNOWN_FIELD);
    fetch_and_settle(&editor, cx);
    let edited = "# a leading comment line\n{ countries { code nope } }";
    editor.update_in(cx, |editor, window, cx| {
        let area = editor.query_input().clone();
        area.update(cx, |area, cx| {
            area.replace_all(edited, window, cx);
            area.move_caret_to(0, window, cx);
        });
    });
    cx.run_until_parked();
    editor.update_in(cx, |editor, window, cx| {
        editor.jump_to_diagnostic(0, window, cx)
    });
    let caret = editor.read_with(cx, |editor, cx| {
        editor.query_input().read(cx).selected_range()
    });
    assert_eq!(caret, 0..0, "a stale range is not jumped to");

    settle(cx);
    editor.update_in(cx, |editor, window, cx| {
        editor.jump_to_diagnostic(0, window, cx)
    });
    let start = edited.find("nope").expect("the field is in the text");
    let caret = editor.read_with(cx, |editor, cx| {
        editor.query_input().read(cx).selected_range()
    });
    assert_eq!(caret, start..start, "the fresh range is jumped to");
}
