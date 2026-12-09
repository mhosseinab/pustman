//! A schema fetch is a send like any other: it leaves a Console entry, also when the
//! answer is not a schema, so a failing fetch can be debugged.

use console::ConsoleStore;
use gpui::TestAppContext;
use http_engine::FakeTransport;

use crate::graphql_redesign_test_support::{countries_request, open_request, settle};

fn graphql_entries(cx: &mut gpui::VisualTestContext) -> Vec<(Option<u16>, String)> {
    cx.read(|cx| {
        cx.global::<ConsoleStore>()
            .entries()
            .iter()
            .filter(|entry| entry.protocol == http_engine::graphql::PROTOCOL)
            .map(|entry| (entry.status, entry.raw_request.clone()))
            .collect()
    })
}

#[gpui::test]
fn test_a_schema_fetch_leaves_a_console_entry(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(
        cx.executor(),
        200,
        include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json"),
    );
    let (editor, cx) = open_request(cx, &transport, countries_request("", ""));
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    settle(cx);

    let entries = graphql_entries(cx);
    assert_eq!(entries.len(), 1, "one entry for the fetch");
    assert_eq!(entries[0].0, Some(200));
    assert!(
        entries[0].1.contains("IntrospectionQuery"),
        "the entry shows the introspection request"
    );
}

#[gpui::test]
fn test_a_fetch_whose_answer_is_not_a_schema_is_still_recorded(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 502, "bad gateway");
    let (editor, cx) = open_request(cx, &transport, countries_request("", ""));
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    settle(cx);

    let entries = graphql_entries(cx);
    assert_eq!(entries.len(), 1, "the failing fetch is in the Console");
    assert_eq!(entries[0].0, Some(502), "with the server's answer");
}
