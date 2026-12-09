//! A row the Params table gains after the tab opened in a read-only workspace refuses
//! typing like the rows that were there: the table keeps the flag for the cells it
//! builds later.

use std::path::Path;

use api_model::{HttpRequest, ItemId};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use pustman_actions::workspace::OpenWorkspace;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace::read_only::is_read_only;

use crate::RequestEditor;

/// The request the test types into: a GET with a URL the edit can extend.
fn request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("https://example.com/ping");
    request
}

/// A workspace folder whose `pustman.json` declares `format_version` — the fact the workspace crate
/// derives read-only-ness from.
fn workspace_file(root: &Path, format_version: &str) {
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Fixture workspace",
        "format_version": format_version,
    });
    let bytes = serde_json::to_string_pretty(&document).expect("the fixture serializes");
    std::fs::write(root.join("pustman.json"), bytes).expect("the fixture file is written");
}

/// The workspace window on the app's real init order, with the request editor wired.
fn workspace_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        workspace::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    (workspace, cx)
}

/// Open `root` as this window's workspace: the real `OpenWorkspace` action and its
/// folder dialog (the `read_only_tests.rs` shape).
fn open_workspace_folder(cx: &mut VisualTestContext, root: &Path) {
    cx.dispatch_action(OpenWorkspace);
    cx.run_until_parked();
    assert!(
        cx.did_prompt_for_paths(),
        "OpenWorkspace asks for the workspace folder in a dialog"
    );
    cx.simulate_path_prompt_response(|_| Some(vec![root.to_path_buf()]));
    cx.run_until_parked();
}

/// One request tab with the cursor in its URL field, the way a user starts editing.
fn open_request_tab(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
) -> Entity<RequestEditor> {
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| RequestEditor::new(request(), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    focus_url_bar(&editor, cx);
    editor
}

/// Put the cursor in the tab's URL field and paint, so keystrokes reach it.
fn focus_url_bar(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    });
    draw_window(cx);
}

#[gpui::test]
fn a_query_param_row_added_in_a_read_only_workspace_rejects_typing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the read-only workspace folder opens");
    workspace_file(root.path(), "2.0");
    let (workspace, cx) = workspace_window(cx);
    open_workspace_folder(cx, root.path());
    assert!(
        cx.read(is_read_only),
        "the fixture workspace opens read-only"
    );
    let editor = open_request_tab(cx, &workspace);

    // A new row, created after the flag was pushed, with the caret in its key cell.
    let table = cx.read(|cx| editor.read(cx).params().read(cx).query_table().clone());
    cx.update(|window, cx| table.update(cx, |table, cx| table.add_row(window, cx)));
    draw_window(cx);
    cx.simulate_input("X-Trace");
    cx.run_until_parked();

    let keys: Vec<String> = cx.read(|cx| {
        table
            .read(cx)
            .rows()
            .into_iter()
            .map(|row| row.key)
            .collect()
    });
    assert_eq!(
        keys,
        vec![String::new()],
        "the added row's key cell refuses typing in a read-only workspace"
    );
}
