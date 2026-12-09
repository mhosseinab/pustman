//! A selection the tree stops drawing moves to its nearest drawn ancestor.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{Auth, Body, Collection, Folder, HttpRequest, ItemId, Method, Request};
use gpui::TestAppContext;
use ui::test_support::init_test;
use workspace_store::{Item, ItemBody, WorkspaceSnapshot};

use super::{CollectionsTree, item_element_id};

fn item(body: ItemBody) -> Item {
    Item {
        body,
        dir: PathBuf::from("collections"),
        path: None,
    }
}

#[gpui::test]
fn test_collapsing_the_folder_of_the_selected_request_selects_the_folder(cx: &mut TestAppContext) {
    let collection_id = ItemId::new();
    let folder_id = ItemId::new();
    let request_id = ItemId::new();
    let items = [
        item(ItemBody::Collection(Collection {
            id: collection_id,
            name: "Users API".to_owned(),
            description: None,
            auth: Auth::Inherit,
            variables: Vec::new(),
            order: vec![folder_id],
            children: Vec::new(),
            extra: BTreeMap::new(),
        })),
        item(ItemBody::Folder(Folder {
            id: folder_id,
            name: "Sessions".to_owned(),
            description: None,
            auth: Auth::Inherit,
            children: Vec::new(),
            order: vec![request_id],
            extra: BTreeMap::new(),
        })),
        item(ItemBody::Request(Request::Http(HttpRequest {
            id: request_id,
            name: "Login".to_owned(),
            method: Method::Post,
            url: "https://api.test/login".to_owned(),
            params: Vec::new(),
            path_variables: Vec::new(),
            headers: Vec::new(),
            body: Body::None,
            auth: Auth::Inherit,
            settings: None,
            examples: Vec::new(),
            extra: BTreeMap::new(),
        }))),
    ];
    let snapshot = WorkspaceSnapshot {
        root: PathBuf::from("fixtures/workspace"),
        items: items
            .into_iter()
            .map(|item| (item.id().expect("an id"), item))
            .collect(),
        problems: Vec::new(),
        read_only: false,
    };
    cx.update(init_test);
    cx.update(crate::navigation::init);
    let (tree, cx) = cx.add_window_view(|_, cx| CollectionsTree::new(snapshot, cx));

    let selected = tree.update(cx, |tree, cx| {
        tree.expanded.insert(collection_id);
        tree.expanded.insert(folder_id);
        tree.reflatten(cx);
        let key = item_element_id(request_id);
        let index = tree
            .navigation
            .index_of(&key, &tree.rows)
            .expect("the request row is drawn");
        tree.navigation.select(key, index);

        tree.expanded.remove(&folder_id);
        tree.reflatten(cx);
        tree.navigation.selected_key().cloned()
    });

    assert_eq!(selected, Some(item_element_id(folder_id)));
}
