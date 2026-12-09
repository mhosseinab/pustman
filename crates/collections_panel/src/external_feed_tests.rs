//! The external feed beyond "an add appears": an edit and a delete made behind the app's
//! back reach the tree, a tree created after its window already opened a workspace (the
//! launch reopen) adopts and watches that folder, and switching folders moves the watch
//! from the old root to the new one. Real `notify` IO over real tempdirs, so real time
//! passes through parking (the `external_tests.rs` seam); every wait is bounded.

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use api_model::ItemId;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use tempfile::TempDir;
use ui::test_support::init_test;
use workspace::{Workspace, WorkspaceOpen};

use crate::tree::{CollectionsTree, TreeRow};

const COLLECTION_ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FC1";
const REQUEST_ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FC2";
const REQUEST_FILE: &str = "collections/pets/list-pets.request.json";

fn write_json(path: &Path, value: serde_json::Value) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the fixture directories are created");
    }
    let bytes = serde_json::to_string_pretty(&value).expect("the fixture serializes");
    std::fs::write(path, bytes).expect("the fixture is written");
}

fn request_json(name: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "http",
        "id": REQUEST_ID,
        "name": name,
        "method": "GET",
        "url": "https://api.example.test/pets",
        "headers": [],
    })
}

/// `pustman.json`, the collection `collection_name` and, in it, the request "List pets".
fn fixture_workspace(root: &Path, collection_name: &str) {
    write_json(
        &root.join("pustman.json"),
        serde_json::json!({
            "id": ItemId::new().to_string(),
            "name": "Feed workspace",
            "format_version": "1.0",
        }),
    );
    write_json(
        &root.join("collections/pets/collection.json"),
        serde_json::json!({
            "id": COLLECTION_ID,
            "name": collection_name,
            "order": [REQUEST_ID],
        }),
    );
    write_json(&root.join(REQUEST_FILE), request_json("List pets"));
}

fn collection_id() -> ItemId {
    ItemId::from_str(COLLECTION_ID).expect("a valid id")
}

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

fn expand_collection(tree: &Entity<CollectionsTree>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        tree.update(cx, |tree, cx| tree.set_expanded(collection_id(), true, cx));
    });
    cx.run_until_parked();
}

fn row_names(tree: &Entity<CollectionsTree>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        tree.read_with(cx, |tree, _| {
            tree.rows()
                .iter()
                .map(TreeRow::name)
                .map(str::to_owned)
                .collect()
        })
    })
}

/// Bounded real-time wait (~2 s) for `done` to hold over the tree's rows.
async fn wait_for_rows(
    tree: &Entity<CollectionsTree>,
    cx: &mut VisualTestContext,
    done: impl Fn(&[String]) -> bool,
) -> bool {
    for _ in 0..20 {
        if done(&row_names(tree, cx)) {
            return true;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    false
}

/// Long enough for a change batch to be debounced, polled and re-read.
async fn settle(cx: &mut VisualTestContext) {
    for _ in 0..5 {
        cx.executor().timer(Duration::from_millis(100)).await;
    }
}

#[gpui::test]
async fn an_external_edit_renaming_a_request_shows_the_new_name_in_the_tree(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let temp = TempDir::new().expect("a scratch workspace folder");
    let root = temp.path();
    fixture_workspace(root, "Pets");

    let (workspace, cx) = app_window(cx);
    open_workspace_folder(&workspace, root, cx);
    let tree = collections_tree(&workspace, cx);
    expand_collection(&tree, cx);
    assert_eq!(row_names(&tree, cx), vec!["Pets", "List pets"]);

    write_json(&root.join(REQUEST_FILE), request_json("List all pets"));

    assert!(
        wait_for_rows(&tree, cx, |rows| rows == ["Pets", "List all pets"]).await,
        "the renamed request shows under its new name only; rows: {:?}",
        row_names(&tree, cx)
    );
}

#[gpui::test]
async fn an_external_delete_removes_the_request_row(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let temp = TempDir::new().expect("a scratch workspace folder");
    let root = temp.path();
    fixture_workspace(root, "Pets");

    let (workspace, cx) = app_window(cx);
    open_workspace_folder(&workspace, root, cx);
    let tree = collections_tree(&workspace, cx);
    expand_collection(&tree, cx);
    assert_eq!(row_names(&tree, cx), vec!["Pets", "List pets"]);

    std::fs::remove_file(root.join(REQUEST_FILE)).expect("the request file is deleted");

    assert!(
        wait_for_rows(&tree, cx, |rows| rows == ["Pets"]).await,
        "the deleted request's row goes; rows: {:?}",
        row_names(&tree, cx)
    );
}

#[gpui::test]
async fn a_tree_created_after_the_workspace_opened_adopts_and_watches_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let temp = TempDir::new().expect("a scratch workspace folder");
    let root = temp.path();
    fixture_workspace(root, "Pets");

    // Only the feed's wiring: no panel registration, so no tree exists while the
    // window opens its workspace — the launch reopen landing first.
    cx.update(|cx| {
        init_test(cx);
        workspace::init(cx);
        crate::external::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    open_workspace_folder(&workspace, root, cx);

    let tree = cx.update(|window, cx| {
        cx.new(|cx| CollectionsTree::new_in_window(crate::empty_snapshot(), window, cx))
    });
    cx.run_until_parked();
    assert_eq!(
        row_names(&tree, cx),
        vec!["Pets"],
        "the late tree adopts the workspace its window already has open"
    );

    write_json(
        &root.join("collections/payments/collection.json"),
        serde_json::json!({
            "id": ItemId::new().to_string(),
            "name": "Payments",
            "order": [],
        }),
    );
    assert!(
        wait_for_rows(&tree, cx, |rows| rows.iter().any(|row| row == "Payments")).await,
        "the adopted folder is watched too; rows: {:?}",
        row_names(&tree, cx)
    );
}

#[gpui::test]
async fn switching_folders_stops_applying_the_old_root_and_follows_the_new_one(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let first = TempDir::new().expect("the first workspace folder");
    let second = TempDir::new().expect("the second workspace folder");
    fixture_workspace(first.path(), "First pets");
    fixture_workspace(second.path(), "Second pets");

    let (workspace, cx) = app_window(cx);
    open_workspace_folder(&workspace, first.path(), cx);
    let tree = collections_tree(&workspace, cx);
    assert_eq!(row_names(&tree, cx), vec!["First pets"]);

    open_workspace_folder(&workspace, second.path(), cx);
    assert!(
        wait_for_rows(&tree, cx, |rows| rows == ["Second pets"]).await,
        "the tree shows the newly opened folder; rows: {:?}",
        row_names(&tree, cx)
    );
    // Let the new watcher arm before the old folder changes.
    settle(cx).await;

    let old_reads = crate::external::disk_reads(first.path());
    write_json(
        &first.path().join("collections/stale/collection.json"),
        serde_json::json!({
            "id": ItemId::new().to_string(),
            "name": "From the old folder",
            "order": [],
        }),
    );
    settle(cx).await;
    assert_eq!(
        row_names(&tree, cx),
        vec!["Second pets"],
        "a change in the folder this window left is never applied"
    );
    assert_eq!(
        crate::external::disk_reads(first.path()),
        old_reads,
        "the old folder is no longer watched or re-read"
    );

    write_json(
        &second.path().join("collections/payments/collection.json"),
        serde_json::json!({
            "id": ItemId::new().to_string(),
            "name": "Payments",
            "order": [],
        }),
    );
    assert!(
        wait_for_rows(&tree, cx, |rows| rows.iter().any(|row| row == "Payments")).await,
        "a change in the new folder reaches the tree; rows: {:?}",
        row_names(&tree, cx)
    );
}
