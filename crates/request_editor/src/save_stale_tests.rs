//! A save writes where the disk holds the request now: a rename behind the app's
//! back (a teammate's `git pull` renaming the request: its name and so its file) followed
//! by a stale snapshot still saves into the renamed file, never back into the old one,
//! and the tab, which did not rename the request itself, takes the new name.

use std::path::{Path, PathBuf};

use api_model::{HttpRequest, ItemId, Request};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

use crate::RequestEditor;
use crate::save::adopt_snapshot;

fn request(id: ItemId, name: &str) -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.id = id;
    request.name = name.to_string();
    request.url = String::from("https://example.com/pets");
    request
}

fn workspace_folder(root: &Path) {
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Rename workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the workspace file serializes"),
    )
    .expect("the workspace file is written");
}

/// A workspace window with `root` open through the real open path, holding `request` as
/// its one tab.
fn open_tab<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
    request: HttpRequest,
) -> (Entity<RequestEditor>, &'a mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        workspace::init(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let root = root.to_path_buf();
    cx.update(|_, cx| {
        let opener = WorkspaceOpen::for_window(workspace.entity_id(), cx)
            .expect("every workspace window has its WorkspaceOpen");
        opener.update(cx, |opener, cx| opener.open_folder(root, cx));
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
    (editor, cx)
}

fn request_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("the directory reads")
        .map(|entry| entry.expect("the entry reads").path())
        .filter(|path| path.to_string_lossy().ends_with(".request.json"))
        .collect();
    files.sort();
    files
}

#[gpui::test]
fn test_a_save_after_a_rename_elsewhere_and_a_stale_snapshot_writes_the_renamed_file(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let root = directory.path().to_path_buf();
    workspace_folder(&root);
    let id = ItemId::new();
    let item = Item {
        body: ItemBody::Request(Request::Http(request(id, "Old pets"))),
        dir: PathBuf::from("collections"),
        path: None,
    };
    let old_path = workspace_store::save_item(&root, &item).expect("the fixture saves");
    // What a watcher read that started before the rename holds.
    let before_the_rename = workspace_store::open(&root).expect("the workspace reads");
    let (editor, cx) = open_tab(cx, &root, request(id, "Old pets"));

    // A teammate renames the request; the pull moves its file.
    let mut renamed = Item {
        path: Some(old_path.clone()),
        ..item
    };
    renamed.set_name("New pets");
    let new_path = workspace_store::save_item(&root, &renamed).expect("the rename lands");
    assert_ne!(new_path, old_path, "the rename moved the file");
    // The stale read lands after it.
    cx.update(|_, cx| adopt_snapshot(&before_the_rename, cx));

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.save(window, cx)));
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        !root.join(&old_path).exists(),
        "the old file never comes back"
    );
    assert_eq!(
        request_files(&root.join("collections")),
        vec![root.join(&new_path)],
        "one file, at the renamed path"
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().name.clone()),
        "New pets",
        "the tab did not rename the request, so it takes the name the file has now"
    );
}
