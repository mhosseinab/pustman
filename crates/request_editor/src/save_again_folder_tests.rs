//! A "save again" pressed while a save runs follows the folder the window has open when
//! it runs: a window that switched folders mid-write never gets the newer draft written
//! back into the folder it left. And the display registry forgets a folder once the last
//! window that had it open closes.

use std::path::{Path, PathBuf};

use api_model::{HttpRequest, ItemId, Request};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

use crate::RequestEditor;
use crate::save::file_for;

fn request(id: ItemId) -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.id = id;
    request.name = String::from("Pets");
    request.url = String::from("https://example.com/pets");
    request
}

fn workspace_folder(root: &Path) {
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Save again workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the workspace file serializes"),
    )
    .expect("the workspace file is written");
}

/// A workspace window with `root` open, holding `request` as its one tab, with the
/// keyboard in the tab's URL field.
fn open_tab<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
    request: HttpRequest,
) -> (
    Entity<Workspace>,
    Entity<RequestEditor>,
    &'a mut VisualTestContext,
) {
    cx.update(init_test);
    cx.update(|cx| {
        workspace::init(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let root = root.to_path_buf();
    cx.update(|_, cx| {
        opener(&workspace, cx).update(cx, |opener, cx| opener.open_folder(root, cx));
    });
    cx.run_until_parked();
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| RequestEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    });
    draw_window(cx);
    (workspace, editor, cx)
}

fn opener(workspace: &Entity<Workspace>, cx: &gpui::App) -> Entity<WorkspaceOpen> {
    WorkspaceOpen::for_window(workspace.entity_id(), cx)
        .expect("every workspace window has its WorkspaceOpen")
}

/// Type `text` at the end of the URL field.
fn type_at_url_end(cx: &mut VisualTestContext, text: &str) {
    cx.simulate_keystrokes("end");
    cx.simulate_input(text);
}

/// The URL the request's file in `root` holds now.
fn url_on_disk(root: &Path, id: ItemId) -> String {
    let snapshot = workspace_store::open(root).expect("the workspace reads");
    match snapshot.items.get(&id).map(|item| &item.body) {
        Some(ItemBody::Request(Request::Http(request))) => request.url.clone(),
        other => panic!("the request is still in the workspace, not {other:?}"),
    }
}

#[gpui::test]
fn a_save_again_after_a_folder_switch_never_writes_into_the_folder_that_closed(
    cx: &mut TestAppContext,
) {
    let first = tempfile::tempdir().expect("the first workspace folder");
    let second = tempfile::tempdir().expect("the second workspace folder");
    workspace_folder(first.path());
    workspace_folder(second.path());
    let id = ItemId::new();
    let item = Item {
        body: ItemBody::Request(Request::Http(request(id))),
        dir: PathBuf::from("collections"),
        path: None,
    };
    workspace_store::save_item(first.path(), &item).expect("the fixture saves");
    let (workspace, editor, cx) = open_tab(cx, first.path(), request(id));

    type_at_url_end(cx, "/v1");
    cx.run_until_parked();
    // One update, so nothing lands in between: a save starts; while it runs the draft
    // moves on and Save is pressed again; and the window switches to the second folder.
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.save(window, cx));
        let url_input = editor.read(cx).url_bar().read(cx).url_input().clone();
        url_input.update(cx, |input, cx| {
            input.set_text("https://example.com/pets/v2", cx);
        });
        editor.update(cx, |editor, cx| editor.save(window, cx));
        let snapshot = workspace_store::open(second.path()).expect("the second folder reads");
        opener(&workspace, cx).update(cx, |opener, cx| opener.set_snapshot(snapshot, cx));
    });
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().url.clone()),
        "https://example.com/pets/v2",
        "the draft moved on while the first save ran"
    );
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        url_on_disk(first.path(), id),
        "https://example.com/pets/v1",
        "the save that was running landed, and the save again did not follow it there"
    );
}

#[gpui::test]
fn closing_the_last_window_on_a_folder_forgets_its_request_files(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the workspace folder");
    workspace_folder(root.path());
    let id = ItemId::new();
    let item = Item {
        body: ItemBody::Request(Request::Http(request(id))),
        dir: PathBuf::from("collections"),
        path: None,
    };
    workspace_store::save_item(root.path(), &item).expect("the fixture saves");
    let (workspace, editor, cx) = open_tab(cx, root.path(), request(id));
    assert!(
        cx.read(|cx| file_for(&id, cx)).is_some(),
        "the open folder's request is known"
    );

    drop(editor);
    drop(workspace);
    cx.update(|_, _| {});
    cx.update(|window, _cx| window.remove_window());
    cx.run_until_parked();

    assert!(
        cx.read(|cx| file_for(&id, cx)).is_none(),
        "no window has the folder open, so its request files are forgotten"
    );
}
