//! A folder or request that no `order` array claims — a file a teammate added by hand,
//! or one a merge left out of its collection's `order` — is still drawn, once, as a root
//! row, with its own claimed children under it rather than beside it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{Auth, Body, Collection, Folder, HttpRequest, ItemId, Method, Request};
use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};
use workspace_store::{Item, ItemBody, WorkspaceSnapshot};

use crate::tree::CollectionsTree;

fn item(body: ItemBody) -> Item {
    Item {
        body,
        dir: PathBuf::from("collections"),
        path: None,
    }
}

fn request(id: ItemId, name: &str) -> Item {
    item(ItemBody::Request(Request::Http(HttpRequest {
        id,
        name: name.to_owned(),
        method: Method::Get,
        url: "https://api.example.test/pets".to_owned(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    })))
}

fn folder(id: ItemId, name: &str, order: Vec<ItemId>) -> Item {
    item(ItemBody::Folder(Folder {
        id,
        name: name.to_owned(),
        description: None,
        auth: Auth::Inherit,
        children: Vec::new(),
        order,
        extra: BTreeMap::new(),
    }))
}

fn collection(id: ItemId, name: &str) -> Item {
    item(ItemBody::Collection(Collection {
        id,
        name: name.to_owned(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: Vec::new(),
        children: Vec::new(),
        extra: BTreeMap::new(),
    }))
}

#[gpui::test]
fn an_item_no_order_claims_is_drawn_as_a_root_row(cx: &mut TestAppContext) {
    let unclaimed_request = ItemId::new();
    let unclaimed_folder = ItemId::new();
    let claimed_child = ItemId::new();
    let items = vec![
        collection(ItemId::new(), "Pets"),
        request(unclaimed_request, "Hand-made request"),
        folder(unclaimed_folder, "Hand-made folder", vec![claimed_child]),
        request(claimed_child, "Inside the folder"),
    ];
    let snapshot = WorkspaceSnapshot {
        root: PathBuf::from("fixtures/workspace"),
        items: items
            .into_iter()
            .map(|item| (item.id().expect("every fixture item has an id"), item))
            .collect(),
        problems: Vec::new(),
        read_only: false,
    };

    cx.update(init_test);
    let (tree, cx) = cx.add_window_view(|_window, cx| CollectionsTree::new(snapshot, cx));
    draw_window(cx);
    let rows = |cx: &gpui::VisualTestContext| {
        cx.read(|cx| {
            tree.read_with(cx, |tree, _| {
                tree.rows()
                    .iter()
                    .map(|row| (row.depth(), row.name().to_owned()))
                    .collect::<Vec<_>>()
            })
        })
    };
    assert_eq!(
        rows(cx),
        vec![
            (0, "Pets".to_owned()),
            (0, "Hand-made folder".to_owned()),
            (0, "Hand-made request".to_owned()),
        ],
        "every unclaimed item is a root row; the folder holds its child back while collapsed"
    );

    cx.update(|_, cx| tree.update(cx, |tree, cx| tree.set_expanded(unclaimed_folder, true, cx)));
    assert_eq!(
        rows(cx),
        vec![
            (0, "Pets".to_owned()),
            (0, "Hand-made folder".to_owned()),
            (1, "Inside the folder".to_owned()),
            (0, "Hand-made request".to_owned()),
        ],
        "the unclaimed folder's own child draws under it, once"
    );
}
