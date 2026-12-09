//! A request whose container chain never reaches a collection is still listed, and its
//! row says it is not in a collection instead of passing its cut-short path off as the
//! whole one.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{Auth, Body, Collection, Folder, HttpRequest, ItemId, Method, Request};
use workspace_store::{Item, ItemBody, WorkspaceSnapshot};

use super::{QuickOpenTarget, listing};

fn item(body: ItemBody) -> Item {
    Item {
        body,
        dir: PathBuf::from("collections"),
        path: None,
    }
}

fn collection(id: ItemId, name: &str, order: Vec<ItemId>) -> Item {
    item(ItemBody::Collection(Collection {
        id,
        name: name.to_owned(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order,
        children: Vec::new(),
        extra: BTreeMap::new(),
    }))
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

fn request(id: ItemId, name: &str) -> Item {
    item(ItemBody::Request(Request::Http(HttpRequest {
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
    })))
}

#[test]
fn a_request_outside_every_collection_is_marked_not_in_a_collection() {
    let (users, sessions, login) = (ItemId::new(), ItemId::new(), ItemId::new());
    let (loose_folder, stray) = (ItemId::new(), ItemId::new());
    let lone = ItemId::new();
    let items = [
        (users, collection(users, "Users", vec![sessions])),
        (sessions, folder(sessions, "Sessions", vec![login])),
        (login, request(login, "Login")),
        // A folder nothing claims, holding a request: the chain stops at the folder.
        (loose_folder, folder(loose_folder, "Archive", vec![stray])),
        (stray, request(stray, "Old login")),
        // A request nothing claims at all.
        (lone, request(lone, "Scratch")),
    ];
    let snapshot = WorkspaceSnapshot {
        root: PathBuf::from("fixtures/workspace"),
        items: items.into_iter().collect(),
        problems: Vec::new(),
        read_only: false,
    };

    let rows: BTreeMap<String, String> = listing(Vec::new(), Some(&snapshot))
        .into_iter()
        .filter(|entry| matches!(entry.target, QuickOpenTarget::Request(_)))
        .map(|entry| (entry.display, entry.detail))
        .collect();

    assert_eq!(
        rows,
        BTreeMap::from([
            (String::from("Users / Sessions / Login"), String::new()),
            (
                String::from("Archive / Old login"),
                String::from("Not in a collection"),
            ),
            (String::from("Scratch"), String::from("Not in a collection")),
        ]),
        "a request no collection reaches says so; one in a collection carries no detail"
    );
}
