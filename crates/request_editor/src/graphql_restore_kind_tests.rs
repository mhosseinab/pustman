//! The GraphQL restore kind claims only GraphQL drafts: an HTTP tab's draft —
//! which would otherwise parse as a GraphQL request with every GraphQL field defaulted —
//! is left to the HTTP kind, and a draft saved under another id is not rebuilt.

use std::collections::BTreeMap;

use api_model::{Auth, Body, GraphQlRequest, HttpRequest, ItemId, Method};
use gpui::{TestAppContext, VisualTestContext};
use ui::test_support::init_test;
use workspace::Workspace;

use super::restore_item_kind;

fn graphql_draft() -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Users"),
        url: String::from("http://example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("{ users { id } }"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn http_draft() -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: String::from("Users"),
        method: Method::Get,
        url: String::from("http://example.test/users"),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::None,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// Whether the GraphQL kind rebuilds a tab from `draft` saved under `item_id`.
fn claims(cx: &mut VisualTestContext, item_id: &str, draft: String) -> bool {
    let kind = restore_item_kind();
    cx.update(|window, cx| kind(item_id, Some(draft), window, cx).is_some())
}

#[gpui::test]
fn test_graphql_restore_kind_rebuilds_a_graphql_draft_and_never_an_http_one(
    cx: &mut TestAppContext,
) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (_workspace, cx) = cx.add_window_view(Workspace::new);

    let graphql = graphql_draft();
    let graphql_json = serde_json::to_string(&graphql).unwrap_or_default();
    assert!(
        claims(cx, &graphql.id.to_string(), graphql_json.clone()),
        "a GraphQL draft is rebuilt as a GraphQL tab"
    );
    assert!(
        !claims(cx, &ItemId::new().to_string(), graphql_json),
        "a draft saved under another id is not rebuilt"
    );

    let http = http_draft();
    let http_json = serde_json::to_string(&http).unwrap_or_default();
    assert!(
        !claims(cx, &http.id.to_string(), http_json),
        "an HTTP draft is left to the HTTP kind"
    );
}
