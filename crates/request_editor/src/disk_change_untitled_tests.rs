//! Only a tab that had a file can lose it: a workspace `Rescan` is relevant to
//! every tab and re-reads the workspace, and a never-saved tab — in no snapshot at all —
//! must not be told that a file it never had "is no longer on disk". A saved tab whose
//! file went away still is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use api_model::{HttpRequest, Request};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace_store::{FsChange, Item as StoreItem, ItemBody, WorkspaceSnapshot};

use super::{FILE_GONE_SELECTOR, mentions_tab};
use crate::RequestEditor;
use crate::save::{RequestFile, install};

fn request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.name = String::from("Untitled pets");
    request.url = String::from("https://example.com/pets");
    request
}

/// The workspace at `root` as a re-read after a rescan finds it: everything but `request`.
fn snapshot_without_the_tab(root: &Path) -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        root: root.to_path_buf(),
        items: BTreeMap::new(),
        problems: Vec::new(),
        read_only: false,
    }
}

fn open_tab(
    cx: &mut TestAppContext,
    request: HttpRequest,
    files: Vec<RequestFile>,
) -> (Entity<RequestEditor>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        workspace::init(cx);
        text_input::init(cx);
        crate::init(cx);
        install(files, cx);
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

/// What the tab's pump does after a relevant batch: apply the fresh re-read.
fn apply_rescan(editor: &Entity<RequestEditor>, root: &Path, cx: &mut VisualTestContext) {
    let id = cx.read(|cx| editor.read(cx).draft().id);
    assert!(
        mentions_tab(&FsChange::Rescan, id, None),
        "a rescan is relevant to every tab, so every tab re-reads"
    );
    let snapshot = snapshot_without_the_tab(root);
    cx.update(|window, cx| {
        let window_handle = window.window_handle();
        editor.update(cx, |editor, cx| {
            editor.apply_disk_snapshot(root, Ok(snapshot), window_handle, window, cx);
        });
    });
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_an_untitled_tab_gets_no_file_gone_banner_after_a_rescan(cx: &mut TestAppContext) {
    let root = PathBuf::from("/workspace/rescanned");
    let (editor, cx) = open_tab(cx, request(), Vec::new());

    apply_rescan(&editor, &root, cx);

    assert!(
        cx.read(|cx| editor.read(cx).file_gone().is_none()),
        "a tab that never had a file has no file to lose"
    );
    assert!(
        cx.debug_bounds(FILE_GONE_SELECTOR).is_none(),
        "no \"no longer on disk\" banner is drawn"
    );
}

#[gpui::test]
fn test_a_saved_tab_whose_file_is_gone_still_gets_the_banner(cx: &mut TestAppContext) {
    let root = PathBuf::from("/workspace/rescanned");
    let request = request();
    let file = RequestFile {
        root: root.clone(),
        item: StoreItem {
            body: ItemBody::Request(Request::Http(request.clone())),
            dir: PathBuf::from("collections"),
            path: Some(PathBuf::from("collections/untitled-pets.json")),
        },
    };
    let (editor, cx) = open_tab(cx, request, vec![file]);

    apply_rescan(&editor, &root, cx);

    assert!(
        cx.read(|cx| {
            editor
                .read(cx)
                .file_gone()
                .is_some_and(|message| message.contains("is no longer on disk"))
        }),
        "a tab whose file went away is flagged"
    );
    assert!(
        cx.debug_bounds(FILE_GONE_SELECTOR).is_some(),
        "and the banner says so"
    );
}
