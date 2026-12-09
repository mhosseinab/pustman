//! A cycle-claimed folder's children draw under it, wherever their names sort: an orphan
//! that a cycle member holds is never an orphan root of its own, open or closed.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{Auth, Body, Folder, HttpRequest, ItemId, Method, Request};
use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use workspace_store::{Item, ItemBody, WorkspaceSnapshot};

use super::{CollectionsTree, TreeRow};

/// A request item as a workspace file would parse into.
fn request_item(id: ItemId, name: &str, method: &str) -> Item {
    Item {
        body: ItemBody::Request(Request::Http(HttpRequest {
            id,
            name: name.to_owned(),
            method: Method::from_token(method).expect("the fixture names a real method token"),
            url: "https://api.test/users".to_owned(),
            params: Vec::new(),
            path_variables: Vec::new(),
            headers: Vec::new(),
            body: Body::None,
            auth: Auth::Inherit,
            settings: None,
            examples: Vec::new(),
            extra: BTreeMap::new(),
        })),
        dir: PathBuf::from("collections"),
        path: None,
    }
}

/// A folder item holding `order` — the child ids in display order (REQ-WSP-01).
fn folder_item(id: ItemId, name: &str, order: Vec<ItemId>) -> Item {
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
        dir: PathBuf::from("collections"),
        path: None,
    }
}

/// A snapshot over `items`, keyed by each item's own id.
fn snapshot(items: Vec<Item>) -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        root: PathBuf::from("fixtures/workspace"),
        items: items
            .into_iter()
            .map(|item| {
                let id = item.id().expect("every fixture item carries its id");
                (id, item)
            })
            .collect(),
        problems: Vec::new(),
        read_only: false,
    }
}

/// Open the tree the way the shell will: a window with the panel as its root view.
fn open_tree(
    snapshot: WorkspaceSnapshot,
    cx: &mut TestAppContext,
) -> (Entity<CollectionsTree>, &mut VisualTestContext) {
    cx.update(init_test);
    let (tree, cx) = cx.add_window_view(|_window, cx| CollectionsTree::new(snapshot, cx));
    draw_window(cx);
    (tree, cx)
}

/// The rows the tree draws, read out of the panel.
fn tree_rows(tree: &Entity<CollectionsTree>, cx: &VisualTestContext) -> Vec<TreeRow> {
    cx.read(|cx| tree.read_with(cx, |tree, _| tree.rows().to_vec()))
}

/// What each row is, as the tree exposes it: how deep it sits and what it is called.
fn row_shapes(rows: &[TreeRow]) -> Vec<(usize, String)> {
    rows.iter()
        .map(|row| (row.depth(), row.name().to_owned()))
        .collect()
}

#[gpui::test]
fn a_child_of_a_cycle_claimed_folder_draws_under_it_even_when_its_name_sorts_first(
    cx: &mut TestAppContext,
) {
    let folder_id = ItemId::new();
    let inner_id = ItemId::new();
    let request_id = ItemId::new();
    let nested_id = ItemId::new();

    // `Zulu` claims itself (a merge artifact), so nothing outside it reaches it, and
    // every name it holds sorts before its own.
    let items = vec![
        folder_item(folder_id, "Zulu", vec![folder_id, request_id, inner_id]),
        folder_item(inner_id, "Beta", vec![nested_id]),
        request_item(request_id, "Alpha", "GET"),
        request_item(nested_id, "Aardvark", "POST"),
    ];
    let (tree, cx) = open_tree(snapshot(items), cx);

    assert_eq!(
        row_shapes(&tree_rows(&tree, cx)),
        vec![(0, "Zulu".to_owned())],
        "a closed cycle folder holds its children back instead of spilling them to the root"
    );

    tree.update(cx, |tree, cx| {
        tree.set_expanded(folder_id, true, cx);
        tree.set_expanded(inner_id, true, cx);
    });
    assert_eq!(
        row_shapes(&tree_rows(&tree, cx)),
        vec![
            (0, "Zulu".to_owned()),
            (1, "Alpha".to_owned()),
            (1, "Beta".to_owned()),
            (2, "Aardvark".to_owned()),
        ],
        "an open cycle folder draws its children under it, in its own order"
    );
}
