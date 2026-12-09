//! The query check's timing and its locations: a second edit inside the debounce
//! restarts the wait, a result computed for older text never lands on newer text, and
//! `diagnose` places problems on later lines, at the end of the text and after non-ASCII
//! characters exactly on the span the user wrote.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use http_engine::graphql_schema::{GraphQlSchema, parse_introspection};
use http_engine::{FakeTransport, HttpClient};
use storage::LocalStore;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{QueryDiagnostic, VALIDATION_DEBOUNCE, diagnose};
use crate::graphql_editor::GraphQlEditor;
use crate::graphql_schema_bar::install_schema_store;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");
const VALID: &str = "{ countries { code } }";

fn countries() -> GraphQlSchema {
    parse_introspection(COUNTRIES.as_bytes()).expect("the Countries fixture parses")
}

/// A GraphQL tab on a valid query, its schema fetched and the first check done.
fn open_checked(cx: &mut TestAppContext) -> (Entity<GraphQlEditor>, &mut VisualTestContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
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
        url: String::from("https://countries.example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: VALID.to_string(),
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
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    advance(cx, VALIDATION_DEBOUNCE * 2);
    assert!(
        problem_count(&editor, cx) == 0,
        "the valid query starts without problems"
    );
    (editor, cx)
}

fn advance(cx: &mut VisualTestContext, by: Duration) {
    cx.executor().advance_clock(by);
    cx.run_until_parked();
    draw_window(cx);
}

fn edit(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, text: &str) {
    editor.update_in(cx, |editor, window, cx| {
        editor
            .query_input()
            .clone()
            .update(cx, |area, cx| area.replace_all(text, window, cx))
    });
    cx.run_until_parked();
}

fn problem_count(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |editor, _| editor.query_diagnostics().len())
}

fn messages(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |editor, _| {
        editor
            .query_diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.message.clone())
            .collect()
    })
}

#[gpui::test]
fn test_a_second_edit_inside_the_debounce_restarts_the_wait(cx: &mut TestAppContext) {
    let (editor, cx) = open_checked(cx);
    let two_thirds = VALIDATION_DEBOUNCE * 2 / 3;

    edit(&editor, cx, "{ countries { code first } }");
    advance(cx, two_thirds);
    edit(&editor, cx, "{ countries { code second } }");
    // Past the first edit's deadline, short of the second's.
    advance(cx, two_thirds);
    assert_eq!(
        problem_count(&editor, cx),
        0,
        "the first edit's check was replaced, so nothing is checked yet"
    );

    advance(cx, VALIDATION_DEBOUNCE);
    let messages = messages(&editor, cx);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages
            .iter()
            .all(|message| message.contains("\"second\"")),
        "only the text standing after the second edit is checked: {messages:?}"
    );
}

#[gpui::test]
fn test_a_result_for_older_text_never_lands_on_newer_text(cx: &mut TestAppContext) {
    let (editor, cx) = open_checked(cx);

    edit(&editor, cx, "{ countries { code nope } }");
    // Keep the check for the older text running past the next edit — a result still in
    // flight when the user types again.
    let older_check = editor.update(cx, |editor, _| editor.diagnostics.pending.take());
    assert!(older_check.is_some(), "the edit scheduled a check");
    advance(cx, VALIDATION_DEBOUNCE / 2);
    edit(&editor, cx, "{ countries { code name } }");

    // The older check finishes first and finds "nope", which the text no longer has.
    advance(cx, VALIDATION_DEBOUNCE * 2 / 3);
    assert_eq!(
        problem_count(&editor, cx),
        0,
        "the older text's problems are dropped, not shown on the newer text"
    );
    drop(older_check);

    advance(cx, VALIDATION_DEBOUNCE);
    assert_eq!(problem_count(&editor, cx), 0, "the newer text is valid");
}

fn only(problems: Vec<QueryDiagnostic>) -> QueryDiagnostic {
    let [problem] = <[QueryDiagnostic; 1]>::try_from(problems)
        .unwrap_or_else(|problems| panic!("one problem, got {problems:?}"));
    problem
}

#[test]
fn test_diagnose_locates_an_unknown_field_on_a_later_line() {
    let schema = countries();
    let text = "query {\n  countries {\n    code\n    nope\n  }\n}\n";
    let problem = only(diagnose(Some(&schema), text).items);
    assert_eq!((problem.line, problem.column), (4, 5));
    assert_eq!(
        text.get(problem.range.clone()),
        Some("nope"),
        "the underline covers the field on line 4: {problem:?}"
    );
}

#[test]
fn test_diagnose_places_an_end_of_text_syntax_error_on_the_last_character() {
    let schema = countries();
    let text = "query {\n  countries {\n    code\n  }\n";
    let problems = diagnose(Some(&schema), text);
    assert!(
        problems.syntax_paused,
        "an unclosed document does not parse"
    );
    let problem = only(problems.items);
    assert_eq!(
        (problem.line, problem.column),
        (5, 1),
        "the error is where the text runs out: {problem:?}"
    );
    assert_eq!(
        problem.range,
        text.len() - 1..text.len(),
        "past the end, the underline falls back to the text's last character"
    );
}

#[test]
fn test_diagnose_counts_columns_in_characters_after_non_ascii_text() {
    let schema = countries();
    let text = "{ country(code: \"é☕\") { nope } }";
    let problem = only(diagnose(Some(&schema), text).items);
    assert_eq!(
        text.get(problem.range.clone()),
        Some("nope"),
        "multi-byte characters before the field do not shift the underline: {problem:?}"
    );
}
