//! A "could not re-read" toast the user closes by hand does not mute the failure: the
//! next change batch that still cannot be read reports it again.

use std::path::Path;
use std::time::Duration;

use api_model::ItemId;
use gpui::{Entity, TestAppContext, VisualTestContext};
use tempfile::TempDir;
use ui::test_support::init_test;
use workspace::{Workspace, WorkspaceOpen};

use crate::tree::CollectionsTree;

/// One collection file's JSON (PRD §6.1): the shape `workspace_store` reads back.
fn collection_json(id: ItemId, name: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id.to_string(),
        "name": name,
        "order": [],
    })
}

/// Write one fixture file, creating its directory the way a checkout would.
fn write_json(path: &Path, value: serde_json::Value) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the fixture directories are created");
    }
    let bytes = serde_json::to_string_pretty(&value).expect("the fixture serializes");
    std::fs::write(path, bytes).expect("the fixture is written");
}

/// The workspace folder at `root` (PRD §6.1): `pustman.json` and one collection,
/// "Pets".
fn fixture_workspace(root: &Path) {
    write_json(
        &root.join("pustman.json"),
        serde_json::json!({
            "id": ItemId::new().to_string(),
            "name": "Feed lifecycle workspace",
            "format_version": "1.0",
        }),
    );
    write_json(
        &root.join("collections/pets/collection.json"),
        collection_json(ItemId::new(), "Pets"),
    );
}

/// One window on the app's real init order: `workspace::init` gives it its
/// [`WorkspaceOpen`], `crate::init` registers the tree and the feed beside it.
fn app_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        workspace::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    (workspace, cx)
}

/// The collections tree `crate::init` registered in `workspace`'s left dock.
fn collections_tree(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Entity<CollectionsTree> {
    cx.read(|cx| {
        workspace
            .read_with(cx, |workspace, cx| {
                workspace
                    .left_dock()
                    .read(cx)
                    .panels()
                    .iter()
                    .find(|panel| panel.panel_id(cx) == crate::PANEL_ID)
                    .map(|panel| {
                        panel
                            .to_any_view()
                            .downcast::<CollectionsTree>()
                            .expect("the Collections panel is the tree")
                    })
            })
            .expect("the Collections panel registers with the workspace")
    })
}

/// Open `root` as this window's workspace through the one door every open lands in
/// ([`WorkspaceOpen::open_folder`]).
fn open_workspace_folder(workspace: &Entity<Workspace>, root: &Path, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        let opener = WorkspaceOpen::for_window(workspace.entity_id(), cx)
            .expect("every workspace window has its WorkspaceOpen");
        opener.update(cx, |opener, cx| {
            opener.open_folder(root.to_path_buf(), cx);
        });
    });
    cx.run_until_parked();
}

/// The toasts on this window's workspace (the shell's toast stack is "how tests read
/// it").
fn toast_count(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> usize {
    cx.read(|cx| workspace.read_with(cx, |workspace, _| workspace.toasts().read(cx).len()))
}

/// Bounded wait for the toast count to reach `want`: the watcher is a real `notify`
/// thread, so this passes real time (the scheduler parks through it) but gives up after
/// ~2 s instead of hanging.
async fn wait_for_toast_count(
    workspace: &Entity<Workspace>,
    want: usize,
    cx: &mut VisualTestContext,
) -> bool {
    for _ in 0..20 {
        if toast_count(workspace, cx) == want {
            return true;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    false
}

#[gpui::test]
async fn a_read_failure_toast_closed_by_hand_shows_again_on_the_next_failed_read(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();

    let temp = TempDir::new().expect("a scratch workspace folder");
    let root = temp.path();
    fixture_workspace(root);

    let (workspace, cx) = app_window(cx);
    open_workspace_folder(&workspace, root, cx);
    let _tree = collections_tree(&workspace, cx);

    std::fs::rename(root.join("pustman.json"), root.join("pustman.json.pulled"))
        .expect("the workspace file moves");
    assert!(
        wait_for_toast_count(&workspace, 1, cx).await,
        "the unreadable workspace reaches the user; toasts: {}",
        toast_count(&workspace, cx)
    );

    // The user closes the toast while the workspace is still unreadable.
    let handles = cx.read(crate::external::failure_toasts);
    assert_eq!(handles.len(), 1, "the feed holds its one failure toast");
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            for handle in handles {
                workspace.dismiss_toast(handle, cx);
            }
        });
    });
    assert_eq!(toast_count(&workspace, cx), 0, "the toast is gone");

    // Another change on disk, and the workspace still cannot be read: the user hears
    // about it again instead of the failure going silent.
    write_json(
        &root.join("collections/payments/collection.json"),
        collection_json(ItemId::new(), "Payments"),
    );
    assert!(
        wait_for_toast_count(&workspace, 1, cx).await,
        "the continuing failure is reported again; toasts: {}",
        toast_count(&workspace, cx)
    );
}
