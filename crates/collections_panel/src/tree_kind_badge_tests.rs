//! The tree's request-type badge: every request row draws the shared
//! `ui::RequestKindBadge` in its one fixed column — the History list's column — and the
//! name starts after it, so a GraphQL request's badge never touches its name.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{Auth, Body, Collection, GraphQlRequest, HttpRequest, ItemId, Method, Request};
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use ui::{REQUEST_KIND_COLUMN_PX, px_to_rems};
use workspace_store::{Item, ItemBody, WorkspaceSnapshot};

use super::CollectionsTree;

fn item(body: ItemBody) -> Item {
    Item {
        body,
        dir: PathBuf::from("collections"),
        path: None,
    }
}

fn http_request(id: ItemId, method: &str) -> Item {
    item(ItemBody::Request(Request::Http(HttpRequest {
        id,
        name: format!("{method} the orders"),
        method: Method::from_token(method).expect("the fixture names a real method"),
        url: "https://api.test/orders".to_owned(),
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

fn graphql_request(id: ItemId) -> Item {
    item(ItemBody::Request(Request::GraphQl(GraphQlRequest {
        id,
        name: "Countries".to_owned(),
        url: "https://countries.example.test/graphql".to_owned(),
        headers: Vec::new(),
        auth: Auth::Inherit,
        query: "{ countries { code } }".to_owned(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    })))
}

fn bounds_of(cx: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
    let leaked: &'static str = selector.leak();
    cx.debug_bounds(leaked)
        .unwrap_or_else(|| panic!("{leaked} renders"))
}

#[gpui::test]
fn test_every_request_badge_has_the_shared_width_and_never_touches_its_name(
    cx: &mut TestAppContext,
) {
    cx.update(init_test);
    cx.update(text_input::init);
    let collection_id = ItemId::new();
    let requests = [ItemId::new(), ItemId::new(), ItemId::new(), ItemId::new()];
    let [get, delete, options, graphql] = requests;
    let items = vec![
        item(ItemBody::Collection(Collection {
            id: collection_id,
            name: "Commerce API".to_owned(),
            description: None,
            auth: Auth::Inherit,
            variables: Vec::new(),
            order: requests.to_vec(),
            children: Vec::new(),
            extra: BTreeMap::new(),
        })),
        http_request(get, "GET"),
        http_request(delete, "DELETE"),
        http_request(options, "OPTIONS"),
        graphql_request(graphql),
    ];
    let snapshot = WorkspaceSnapshot {
        root: PathBuf::from("fixtures/workspace"),
        items: items
            .into_iter()
            .map(|item| (item.id().expect("fixture items carry ids"), item))
            .collect(),
        problems: Vec::new(),
        read_only: false,
    };
    let (tree, cx) =
        cx.add_window_view(|window, cx| CollectionsTree::new_in_window(snapshot, window, cx));
    tree.update(cx, |tree, cx| tree.set_expanded(collection_id, true, cx));
    draw_window(cx);

    let column =
        cx.update(|window, _| px_to_rems(REQUEST_KIND_COLUMN_PX).to_pixels(window.rem_size()));
    for id in requests {
        let badge = bounds_of(cx, format!("tree-item-{id}-method"));
        let name = bounds_of(cx, format!("tree-item-{id}-name"));
        assert_eq!(
            badge.size.width, column,
            "the badge is the shared column History draws too"
        );
        assert!(
            badge.right() <= name.left(),
            "the badge ({badge:?}) ends before the name ({name:?}) starts"
        );
    }
    let graphql_badge = bounds_of(cx, format!("tree-item-{graphql}-method"));
    let get_badge = bounds_of(cx, format!("tree-item-{get}-method"));
    let graphql_name = bounds_of(cx, format!("tree-item-{graphql}-name"));
    let get_name = bounds_of(cx, format!("tree-item-{get}-name"));
    assert_eq!(
        graphql_badge.left(),
        get_badge.left(),
        "a GraphQL badge sits in the same column as a method"
    );
    assert_eq!(
        graphql_name.left(),
        get_name.left(),
        "so the names line up down the tree"
    );
}
