//! The GraphQL tab's flows beyond the four: Ctrl-S writes a
//! `.graphql.json` file and a failed write toasts, Cancel stops the send, a 200 with
//! `errors[]` shows the errors panel, the operation menu picks by click, and unresolved
//! `{{variables}}` raise the shared pre-send bar.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use api_model::{Auth, GraphQlRequest, ItemId, Request, Workspace as WorkspaceDocument};
use gpui::{
    AppContext, Entity, Focusable, Modifiers, OperatingSystem, TestAppContext, VisualTestContext,
};
use http_engine::{FakeTransport, HttpClient};
use response_viewer::graphql_errors::GRAPHQL_ERRORS_SELECTOR;
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test};
use workspace::{Item, Workspace};
use workspace_store::ItemBody;

use crate::graphql_editor::{GraphQlEditor, OPERATION_TRIGGER_SELECTOR};
use crate::save::{RequestFile, install};
use crate::send::set_http_client;
use crate::unresolved_warning::UNRESOLVED_WARNING_SELECTOR;

fn graphql_request(url: &str, query: &str) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: url.to_string(),
        headers: Vec::new(),
        auth: Auth::None,
        query: query.to_string(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

/// Write `request` into the workspace at `root` and return its registry entry, as the
/// app's workspace wiring would.
fn place_request(root: &Path, request: &GraphQlRequest) -> RequestFile {
    let item = workspace_store::Item {
        body: ItemBody::Request(Request::GraphQl(request.clone())),
        dir: PathBuf::from("collections"),
        path: None,
    };
    let written = workspace_store::save_item(root, &item).expect("the fixture request saves");
    RequestFile {
        root: root.to_path_buf(),
        item: workspace_store::Item {
            path: Some(written),
            ..item
        },
    }
}

/// Make `root` a read-only workspace: a newer `format_version` (REQ-WSP-04).
fn declare_newer_format(root: &Path) {
    let document = WorkspaceDocument {
        id: ItemId::new(),
        name: String::from("Read-only workspace"),
        format_version: String::from("2.0"),
        extra: BTreeMap::new(),
    };
    workspace_store::save_item(
        root,
        &workspace_store::Item {
            body: ItemBody::Workspace(document),
            dir: PathBuf::new(),
            path: None,
        },
    )
    .expect("the workspace document saves");
}

/// A workspace window holding `request` in a GraphQL tab, sending through `transport`,
/// with `files` installed and the cursor in the query editor.
fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    request: GraphQlRequest,
    files: Vec<RequestFile>,
) -> (Entity<GraphQlEditor>, &'a mut VisualTestContext) {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        install(files, cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.update(|window, cx| {
        let query = editor.read(cx).query_input().clone();
        let focus = query.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    (editor, cx)
}

fn keys(cx: &VisualTestContext, key: &str) -> String {
    let os = cx.read(|cx| cx.platform_info().os);
    let modifier = if os == OperatingSystem::Mac {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

#[gpui::test]
fn test_ctrl_s_writes_the_graphql_file_and_clears_dirty(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let request = graphql_request("https://example.com/graphql", "");
    let file = place_request(directory.path(), &request);
    let written = file.item.path.clone().expect("the fixture has a file");
    assert!(
        written.to_string_lossy().ends_with(".graphql.json"),
        "a GraphQL request lives in a .graphql.json file: {}",
        written.display()
    );
    let transport = FakeTransport::new(cx.executor());
    let (editor, cx) = open_editor(cx, &transport, request, vec![file]);

    cx.simulate_input("{ countries { code } }");
    cx.run_until_parked();
    assert!(cx.read(|cx| editor.read_with(cx, |editor, cx| editor.is_dirty(cx))));

    let save = keys(cx, "s");
    cx.simulate_keystrokes(&save);
    cx.run_until_parked();

    let on_disk = std::fs::read_to_string(directory.path().join(&written))
        .expect("the request's file is there");
    let saved: Request = serde_json::from_str(&on_disk).expect("the file is the request's JSON");
    let Request::GraphQl(saved) = saved else {
        panic!("the file holds a GraphQL request");
    };
    assert_eq!(
        saved.query, "{ countries { code } }",
        "Ctrl-S writes the edited query"
    );
    assert!(
        !cx.read(|cx| editor.read_with(cx, |editor, cx| editor.is_dirty(cx))),
        "a successful save clears the dirty dot"
    );
}

#[gpui::test]
fn test_a_failed_graphql_save_shows_a_toast_and_stays_dirty(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let request = graphql_request("https://example.com/graphql", "");
    let file = place_request(directory.path(), &request);
    let written = file.item.path.clone().expect("the fixture has a file");
    declare_newer_format(directory.path());
    let transport = FakeTransport::new(cx.executor());
    let (editor, cx) = open_editor(cx, &transport, request, vec![file]);

    cx.simulate_input("{ countries { code } }");
    cx.run_until_parked();
    let save = keys(cx, "s");
    cx.simulate_keystrokes(&save);
    cx.run_until_parked();
    draw_window(cx);

    let message = format!(
        "Could not save {} — read-only: pustman.json declares format_version 2.0",
        directory.path().join(&written).display()
    );
    let selector: &'static str = toast_message_selector(&message).leak();
    assert!(
        cx.debug_bounds(selector).is_some(),
        "the failed save is reported in a toast naming the file and the reason"
    );
    assert!(cx.read(|cx| editor.read_with(cx, |editor, cx| editor.is_dirty(cx))));
}

#[gpui::test]
fn test_cancel_stops_the_graphql_send(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_secs(30), 200, r#"{"data":{}}"#);
    let request = graphql_request("http://example.test/graphql", "{ me { id } }");
    let (editor, cx) = open_editor(cx, &transport, request, Vec::new());

    let send = keys(cx, "enter");
    cx.simulate_keystrokes(&send);
    cx.run_until_parked();
    assert!(cx.read(|cx| editor.read_with(cx, |editor, _| editor.is_sending())));

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        !cx.read(|cx| editor.read_with(cx, |editor, _| editor.is_sending())),
        "Escape cancels the send in flight"
    );
    assert_eq!(transport.dropped(), 1, "the transport's send was dropped");
    assert!(
        cx.read(|cx| editor.read_with(cx, |editor, cx| {
            editor.response_view().read(cx).response().is_none()
        })),
        "no response lands after the cancel"
    );
}

#[gpui::test]
fn test_a_response_with_errors_shows_the_graphql_errors_panel(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(
        cx.executor(),
        200,
        r#"{"data":null,"errors":[{"message":"Cannot query field \"nope\""}]}"#,
    );
    let request = graphql_request("http://example.test/graphql", "{ nope }");
    let (_editor, cx) = open_editor(cx, &transport, request, Vec::new());

    let send = keys(cx, "enter");
    cx.simulate_keystrokes(&send);
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        cx.debug_bounds(GRAPHQL_ERRORS_SELECTOR).is_some(),
        "the response's errors[] show in the GraphQL errors panel"
    );
}

#[gpui::test]
fn test_clicking_an_operation_in_the_menu_chooses_it(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let request = graphql_request(
        "http://example.test/graphql",
        "query Users { users { id } }\nmutation Rename { rename }",
    );
    let (editor, cx) = open_editor(cx, &transport, request, Vec::new());
    assert_eq!(
        cx.read(|cx| editor.read_with(cx, |editor, _| editor.draft().operation_name.clone()))
            .as_deref(),
        Some("Users"),
        "several operations open with the first one chosen"
    );
    assert!(
        !cx.read(|cx| editor.read_with(cx, |editor, cx| editor.is_dirty(cx))),
        "the default choice does not dirty the tab"
    );

    let trigger = cx
        .debug_bounds(OPERATION_TRIGGER_SELECTOR)
        .expect("the operation picker is on screen");
    cx.simulate_click(trigger.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    let entry = cx
        .debug_bounds("Rename")
        .expect("the menu lists the document's operations");
    cx.simulate_click(entry.center(), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(
        cx.read(|cx| editor.read_with(cx, |editor, _| editor.draft().operation_name.clone()))
            .as_deref(),
        Some("Rename"),
        "clicking an operation chooses it"
    );
}

#[gpui::test]
fn test_unresolved_variables_raise_the_presend_bar_instead_of_sending(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, r#"{"data":{}}"#);
    let request = graphql_request("http://example.test/graphql", "{ user(id: {{userId}}) }");
    let (editor, cx) = open_editor(cx, &transport, request, Vec::new());

    let send = keys(cx, "enter");
    cx.simulate_keystrokes(&send);
    cx.run_until_parked();
    draw_window(cx);

    let names = cx.read(|cx| {
        editor.read_with(cx, |editor, _| {
            editor
                .unresolved_warning()
                .map(|warning| warning.names().to_vec())
        })
    });
    assert_eq!(names, Some(vec![String::from("userId")]));
    assert!(cx.debug_bounds(UNRESOLVED_WARNING_SELECTOR).is_some());
    assert!(
        transport.requests().is_empty(),
        "nothing goes out until the user chooses Send anyway"
    );
}
