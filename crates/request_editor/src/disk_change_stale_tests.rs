//! A snapshot read before a delete landed can bring the deleted request's placement
//! back for a moment (`save::adopt_snapshot` takes each snapshot as it comes). The tab
//! is flagged gone by then, and a flagged tab never writes: Save must not resurrect the
//! file.

use std::path::{Path, PathBuf};

use api_model::{HttpRequest, ItemId, Request};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace_store::{Item as StoreItem, ItemBody, WorkspaceSnapshot};

use crate::RequestEditor;
use crate::save::{RequestFile, adopt_snapshot, file_for, install};

fn request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.name = String::from("Stale pets");
    request.url = String::from("https://example.com/pets");
    request
}

/// `root` as a workspace holding `request`, written to disk.
fn written(root: &Path, request: &HttpRequest) -> RequestFile {
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Stale workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the workspace file serializes"),
    )
    .expect("the workspace file is written");
    let item = StoreItem {
        body: ItemBody::Request(Request::Http(request.clone())),
        dir: PathBuf::from("collections"),
        path: None,
    };
    let path = workspace_store::save_item(root, &item).expect("the request saves");
    RequestFile {
        root: root.to_path_buf(),
        item: StoreItem {
            path: Some(path),
            ..item
        },
    }
}

fn open_tab(
    cx: &mut TestAppContext,
    request: HttpRequest,
    file: RequestFile,
) -> (Entity<RequestEditor>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        workspace::init(cx);
        text_input::init(cx);
        crate::init(cx);
        install([file], cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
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

#[gpui::test]
fn test_a_stale_snapshot_cannot_make_a_gone_tab_resurrect_its_file(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let root = directory.path().to_path_buf();
    let request = request();
    let file = written(&root, &request);
    let on_disk = root.join(file.item.path.clone().expect("the file has a path"));
    // The snapshot a re-read took before the delete: it still holds the request.
    let stale = workspace_store::open(&root).expect("the workspace reads");
    let (editor, cx) = open_tab(cx, request.clone(), file);

    // The delete, and the re-read after it: the tab is flagged and its target dropped.
    std::fs::remove_file(&on_disk).expect("the file is deleted");
    let fresh = WorkspaceSnapshot {
        root: root.clone(),
        items: Default::default(),
        problems: Vec::new(),
        read_only: false,
    };
    cx.update(|window, cx| {
        let handle = window.window_handle();
        editor.update(cx, |editor, cx| {
            editor.apply_disk_snapshot(&root, Ok(fresh), handle, window, cx);
        });
    });
    assert!(
        cx.read(|cx| editor.read(cx).file_gone().is_some()),
        "the tab is flagged"
    );

    // The stale read lands late and brings the placement back.
    cx.update(|_, cx| adopt_snapshot(&stale, cx));
    assert!(
        cx.read(|cx| file_for(&request.id, cx)).is_some(),
        "the stale snapshot re-added the placement (the case under test)"
    );

    // The user saves (a save writes the draft whether or not it changed).
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.save(window, cx)));
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        !on_disk.exists(),
        "a tab flagged gone never writes its file back"
    );
    assert!(
        cx.read(|cx| editor.read(cx).file_gone().is_some()),
        "the tab stays flagged"
    );
}
