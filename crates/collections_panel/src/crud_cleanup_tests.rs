//! What CRUD leaves on disk at the edges: writes still queued when the tree goes away
//! with its window land anyway, a deleted container takes the children its `order`
//! lists even when their files sit elsewhere, and a failed duplicate's rollback takes
//! the directories it made along with its files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use api_model::{Auth, Body, Collection, Folder, HttpRequest, ItemId, Method, Request};
use gpui::TestAppContext;
use tempfile::TempDir;
use ui::test_support::init_test;
use workspace_store::{Item, ItemBody, save_item};

use crate::crud::with_rollback;
use crate::tree::CollectionsTree;

fn workspace_file(root: &Path) {
    let item = Item {
        body: ItemBody::Workspace(api_model::Workspace {
            id: ItemId::new(),
            name: String::from("CRUD cleanup fixture"),
            format_version: String::from(workspace_store::FORMAT_VERSION),
            extra: BTreeMap::new(),
        }),
        dir: PathBuf::new(),
        path: None,
    };
    save_item(root, &item).expect("the workspace file writes");
}

fn collection(id: ItemId, name: &str, order: Vec<ItemId>) -> Item {
    Item {
        body: ItemBody::Collection(Collection {
            id,
            name: name.to_owned(),
            description: None,
            auth: Auth::Inherit,
            variables: Vec::new(),
            order,
            children: Vec::new(),
            extra: BTreeMap::new(),
        }),
        dir: PathBuf::from("collections"),
        path: None,
    }
}

fn folder(id: ItemId, name: &str, dir: &str, order: Vec<ItemId>) -> Item {
    Item {
        body: ItemBody::Folder(Folder {
            id,
            name: name.to_owned(),
            description: None,
            auth: Auth::Inherit,
            children: Vec::new(),
            order,
            extra: BTreeMap::new(),
        }),
        dir: PathBuf::from(dir),
        path: None,
    }
}

fn request(id: ItemId, name: &str, dir: &str) -> Item {
    Item {
        body: ItemBody::Request(Request::Http(HttpRequest {
            id,
            name: name.to_owned(),
            method: Method::Get,
            url: String::from("https://api.test/users"),
            params: Vec::new(),
            path_variables: Vec::new(),
            headers: Vec::new(),
            body: Body::None,
            auth: Auth::Inherit,
            settings: None,
            examples: Vec::new(),
            extra: BTreeMap::new(),
        })),
        dir: PathBuf::from(dir),
        path: None,
    }
}

/// A window whose root view is a tree over the workspace at `root`.
fn tree_window<'a>(
    root: &Path,
    cx: &'a mut TestAppContext,
) -> (
    gpui::Entity<CollectionsTree>,
    &'a mut gpui::VisualTestContext,
) {
    cx.update(init_test);
    let snapshot = workspace_store::open(root).expect("the seeded workspace opens");
    let (tree, cx) = cx.add_window_view(|_window, cx| CollectionsTree::new(snapshot, cx));
    cx.run_until_parked();
    (tree, cx)
}

fn names_on_disk(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = workspace_store::open(root)
        .expect("the workspace still opens")
        .items
        .values()
        .filter(|item| matches!(item.body, ItemBody::Request(_)))
        .map(Item::name)
        .collect();
    names.sort();
    names
}

#[gpui::test]
fn writes_still_queued_when_the_window_closes_land_on_disk(cx: &mut TestAppContext) {
    let temp = TempDir::new().expect("a scratch workspace folder");
    let root = temp.path().to_path_buf();
    workspace_file(&root);
    let (collection_id, alpha_id, beta_id) = (ItemId::new(), ItemId::new(), ItemId::new());
    save_item(
        &root,
        &collection(collection_id, "Users API", vec![alpha_id, beta_id]),
    )
    .expect("the collection writes");
    save_item(&root, &request(alpha_id, "Alpha", "collections/users-api"))
        .expect("the first request writes");
    save_item(&root, &request(beta_id, "Beta", "collections/users-api"))
        .expect("the second request writes");
    let (tree, cx) = tree_window(&root, cx);

    // Two renames in one update: the first takes the write slot, the second waits in
    // the queue — and the window closes before either has run.
    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.commit_rename(alpha_id, String::from("Alpha renamed"), window, cx);
            tree.commit_rename(beta_id, String::from("Beta renamed"), window, cx);
        });
    });
    drop(tree);
    cx.update(|window, _cx| window.remove_window());
    cx.run_until_parked();

    assert_eq!(
        names_on_disk(&root),
        vec![String::from("Alpha renamed"), String::from("Beta renamed")],
        "both the write in flight and the one still queued landed"
    );
}

#[gpui::test]
fn deleting_a_folder_removes_a_listed_child_whose_file_lives_elsewhere(cx: &mut TestAppContext) {
    let temp = TempDir::new().expect("a scratch workspace folder");
    let root = temp.path().to_path_buf();
    workspace_file(&root);
    let (collection_id, folder_id) = (ItemId::new(), ItemId::new());
    let (inside_id, stray_id, shared_id) = (ItemId::new(), ItemId::new(), ItemId::new());
    // The folder lists three children: one filed inside its directory, one whose file
    // sits in the collection's directory instead (a hand edit), and one the collection
    // also claims (a merge artifact), whose file sits there too.
    save_item(
        &root,
        &collection(collection_id, "Users API", vec![folder_id, shared_id]),
    )
    .expect("the collection writes");
    save_item(
        &root,
        &folder(
            folder_id,
            "Sessions",
            "collections/users-api",
            vec![inside_id, stray_id, shared_id],
        ),
    )
    .expect("the folder writes");
    save_item(
        &root,
        &request(inside_id, "Inside", "collections/users-api/sessions"),
    )
    .expect("the filed child writes");
    save_item(&root, &request(stray_id, "Stray", "collections/users-api"))
        .expect("the stray child writes");
    save_item(
        &root,
        &request(shared_id, "Shared", "collections/users-api"),
    )
    .expect("the shared child writes");
    let (tree, cx) = tree_window(&root, cx);

    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| tree.confirm_delete(folder_id, window, cx));
    });
    cx.run_until_parked();

    assert!(
        !root
            .join("collections/users-api/stray.request.json")
            .exists(),
        "the child filed outside the folder's directory went with it"
    );
    assert_eq!(
        names_on_disk(&root),
        vec![String::from("Shared")],
        "a child another container still claims keeps its file; nothing else is left"
    );
}

#[gpui::test]
fn a_failed_duplicates_rollback_removes_the_directories_it_made() {
    let temp = TempDir::new().expect("a scratch workspace folder");
    let root = temp.path();
    // What a duplicate of a folder holding a folder had written before it failed: the
    // copy's file in its own slug directory, and a nested copy inside that.
    let written = [
        PathBuf::from("collections/users-api/copy-of-sessions/folder.json"),
        PathBuf::from("collections/users-api/copy-of-sessions/inner/folder.json"),
        PathBuf::from("collections/users-api/copy-of-sessions/inner/login.request.json"),
    ];
    for file in &written {
        let full = root.join(file);
        std::fs::create_dir_all(full.parent().expect("a file sits in a directory"))
            .expect("the directory is made");
        std::fs::write(full, b"{}\n").expect("the file is written");
    }
    // The original beside it must survive.
    std::fs::create_dir_all(root.join("collections/users-api/sessions"))
        .expect("the original's directory");

    let message = with_rollback(String::from("Could not duplicate"), root, &written);

    assert_eq!(
        message, "Could not duplicate",
        "nothing failed to come off, so nothing is appended"
    );
    assert!(
        !root.join("collections/users-api/copy-of-sessions").exists(),
        "the copy's slug directories went with its files"
    );
    assert!(
        root.join("collections/users-api/sessions").exists(),
        "the original's directory stays"
    );
}
