//! The GraphQL editor (REQ-GQL-01): `NewGraphQlRequest` opens one, the variables
//! editor names the line and column of its JSON error, the operation picker lists the
//! document's operations only when it has several, and Send posts the GraphQL body.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, OperatingSystem, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient, RequestBody};
use pustman_actions::workspace::NewGraphQlRequest;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{GraphQlEditor, OPERATION_PICKER_SELECTOR, VARIABLES_ERROR_SELECTOR};
use crate::send::set_http_client;

fn graphql_request(query: &str, variables: &str) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Users"),
        url: String::from("http://example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: query.to_string(),
        variables: variables.to_string(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn init(cx: &mut TestAppContext, transport: &FakeTransport) {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap must bind every entry: {problems:?}"
        );
    });
}

fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    request: GraphQlRequest,
) -> (Entity<GraphQlEditor>, &'a mut VisualTestContext) {
    init(cx, transport);
    let (editor, cx) = cx.add_window_view(|window, cx| GraphQlEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    });
    draw_window(cx);
    (editor, cx)
}

fn send_keys(cx: &VisualTestContext) -> &'static str {
    let os = cx.read(|cx| cx.platform_info().os);
    if os == OperatingSystem::Mac {
        "cmd-enter"
    } else {
        "ctrl-enter"
    }
}

#[gpui::test]
fn new_graphql_request_opens_editor(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    init(cx, &transport);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);

    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    draw_window(cx);

    let (tab_count, active_is_graphql) = cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            let pane = workspace.center_pane().read(cx);
            (
                pane.item_ids().len(),
                pane.active_item()
                    .map(|item| item.to_any_view().downcast::<GraphQlEditor>().is_ok()),
            )
        })
    });
    assert_eq!(tab_count, 1, "NewGraphQlRequest opens one tab");
    assert_eq!(
        active_is_graphql,
        Some(true),
        "the tab NewGraphQlRequest opened is a GraphQL editor"
    );
}

#[gpui::test]
fn invalid_variables_shows_line_and_column(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let (editor, cx) = open_editor(cx, &transport, graphql_request("{ me { id } }", ""));
    editor.update(cx, |editor, cx| editor.set_variables_open(true, cx));

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .variables_input()
                .update(cx, |area, cx| area.set_text("{\n  \"id\": \n}", cx));
        });
    });
    cx.run_until_parked();
    draw_window(cx);

    let error = cx.read(|cx| {
        editor.read_with(cx, |editor, _| {
            editor.variables_error().map(|error| error.to_string())
        })
    });
    let error = error.expect("variables that are not JSON show an error");
    assert!(
        error.contains("line 3, column 1"),
        "the error names the line and column of the mistake: {error}"
    );
    assert!(
        cx.debug_bounds(VARIABLES_ERROR_SELECTOR).is_some(),
        "the error is on screen under the variables editor"
    );

    cx.simulate_keystrokes(send_keys(cx));
    cx.run_until_parked();
    assert!(
        transport.requests().is_empty(),
        "a request with invalid variables is never sent"
    );

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .variables_input()
                .update(cx, |area, cx| area.set_text("{\"id\": 1}", cx));
        });
    });
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.read(|cx| editor.read_with(cx, |editor, _| editor.variables_error().is_none())),
        "fixing the variables clears the error"
    );
    assert!(cx.debug_bounds(VARIABLES_ERROR_SELECTOR).is_none());
}

#[gpui::test]
fn operation_picker_lists_names_when_several(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let (editor, cx) = open_editor(
        cx,
        &transport,
        graphql_request("query Only { me { id } }", ""),
    );
    assert!(
        cx.debug_bounds(OPERATION_PICKER_SELECTOR).is_none(),
        "one operation needs no picker"
    );

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.query_input().update(cx, |area, cx| {
                area.set_text(
                    "query Users { users { id } }\nmutation Rename($id: ID!) { rename(id: $id) }",
                    cx,
                )
            });
        });
    });
    cx.run_until_parked();
    draw_window(cx);

    let (names, chosen) = cx.read(|cx| {
        editor.read_with(cx, |editor, _| {
            (
                editor.operation_names().to_vec(),
                editor.draft().operation_name.clone(),
            )
        })
    });
    assert_eq!(names, vec![String::from("Users"), String::from("Rename")]);
    assert_eq!(
        chosen.as_deref(),
        Some("Users"),
        "the first operation is chosen until the user picks another"
    );
    assert!(
        cx.debug_bounds(OPERATION_PICKER_SELECTOR).is_some(),
        "several operations show the picker"
    );

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_operation_name(String::from("Rename"), cx)
        });
    });
    assert_eq!(
        cx.read(|cx| editor.read_with(cx, |editor, _| editor.draft().operation_name.clone()))
            .as_deref(),
        Some("Rename")
    );
}

#[gpui::test]
fn send_posts_graphql_body(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, r#"{"data":{"users":[]}}"#);
    let mut request = graphql_request(
        "query Users { users { id } }\nquery Other { other }",
        "{\"limit\": 2}",
    );
    request.operation_name = Some(String::from("Users"));
    let (editor, cx) = open_editor(cx, &transport, request);

    cx.simulate_keystrokes(send_keys(cx));
    cx.run_until_parked();
    draw_window(cx);

    let sent = transport.requests();
    assert_eq!(sent.len(), 1, "Send goes out exactly once");
    assert_eq!(sent[0].method.as_str(), "POST", "GraphQL is sent as a POST");
    assert_eq!(sent[0].url.as_str(), "http://example.test/graphql");
    let RequestBody::Bytes(body) = &sent[0].body else {
        panic!("the GraphQL body is JSON bytes, got {:?}", sent[0].body);
    };
    let body: serde_json::Value = serde_json::from_slice(body).expect("the GraphQL body is JSON");
    assert_eq!(
        body,
        serde_json::json!({
            "query": "query Users { users { id } }\nquery Other { other }",
            "variables": {"limit": 2},
            "operationName": "Users",
        })
    );
    assert!(
        sent[0]
            .headers
            .iter()
            .chain(&sent[0].auto_headers)
            .any(|header| header.name == "Content-Type" && header.value == "application/json"),
        "the body goes out as JSON"
    );
    let has_response = cx.read(|cx| {
        editor.read_with(cx, |editor, cx| {
            editor.response_view().read(cx).response().is_some()
        })
    });
    assert!(has_response, "the response lands in the response viewer");
}
