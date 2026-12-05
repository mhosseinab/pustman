//! A GraphQL tab's saved draft restores as a GraphQL tab even when its preserved fields
//! carry a top-level `method`: the HTTP kind, asked first, never claims it,
//! and the GraphQL kind does.

use std::collections::BTreeMap;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, TestAppContext};
use ui::test_support::init_test;
use workspace::{Item, Workspace};

use super::{GraphQlEditor, restore_item_kind};

fn graphql_draft_with_method() -> GraphQlRequest {
    let mut extra = BTreeMap::new();
    extra.insert(String::from("method"), serde_json::Value::from("POST"));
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
        extra,
    }
}

#[gpui::test]
fn test_a_graphql_draft_carrying_a_method_field_restores_as_a_graphql_tab(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (_workspace, cx) = cx.add_window_view(Workspace::new);
    let request = graphql_draft_with_method();
    let item_id = request.id.to_string();
    let saved = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request.clone(), window, cx));
        editor.read(cx).serialize_draft(cx)
    });

    let http_kind = crate::restore_item_kind();
    let graphql_kind = restore_item_kind();
    let http_claims =
        cx.update(|window, cx| http_kind(&item_id, saved.clone(), window, cx).is_some());
    assert!(
        !http_claims,
        "the HTTP kind never claims a GraphQL tab's draft, `method` field or not"
    );
    let rebuilt = cx.update(|window, cx| {
        graphql_kind(&item_id, saved, window, cx)
            .and_then(|item| item.to_any_view().downcast::<GraphQlEditor>().ok())
            .map(|editor| editor.read(cx).draft().clone())
    });
    assert_eq!(
        rebuilt,
        Some(request),
        "the GraphQL kind rebuilds the draft whole, its preserved `method` included"
    );
}
