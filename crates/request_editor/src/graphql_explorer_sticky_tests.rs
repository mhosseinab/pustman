//! Folding and unfolding a section whose header is pinned over a scrolled tree.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{EXPLORER_STICKY_SECTION_SELECTOR, ExplorerRow};
use crate::graphql_editor::GraphQlEditor;
use crate::send::set_http_client;

const QUERY_FIELDS: usize = 40;

/// A schema whose Query has enough fields to scroll, plus a small Mutation.
fn schema() -> String {
    let object = |name: &str| serde_json::json!({ "kind": "OBJECT", "name": name, "ofType": null });
    let field = |name: String| {
        serde_json::json!({
            "name": name, "description": null, "args": [], "type": object("Item"),
            "isDeprecated": false, "deprecationReason": null
        })
    };
    let root = |name: &str, fields: Vec<serde_json::Value>| {
        serde_json::json!({
            "kind": "OBJECT", "name": name, "description": null, "fields": fields,
            "inputFields": null, "interfaces": [], "enumValues": null, "possibleTypes": null
        })
    };
    let query = (0..QUERY_FIELDS)
        .map(|i| field(format!("item{i:02}")))
        .collect();
    let mutation = vec![field(String::from("renameItem"))];
    let item = serde_json::json!({
        "kind": "OBJECT", "name": "Item", "description": null,
        "fields": [{
            "name": "id", "description": null, "args": [],
            "type": { "kind": "SCALAR", "name": "ID", "ofType": null },
            "isDeprecated": false, "deprecationReason": null
        }],
        "inputFields": null, "interfaces": [], "enumValues": null, "possibleTypes": null
    });
    let id = serde_json::json!({
        "kind": "SCALAR", "name": "ID", "description": null, "fields": null,
        "inputFields": null, "interfaces": null, "enumValues": null, "possibleTypes": null
    });
    serde_json::json!({ "data": { "__schema": {
        "queryType": { "name": "Query" },
        "mutationType": { "name": "Mutation" },
        "subscriptionType": null,
        "types": [root("Query", query), root("Mutation", mutation), item, id],
        "directives": []
    }}})
    .to_string()
}

fn open(cx: &mut TestAppContext) -> (Entity<GraphQlEditor>, &mut VisualTestContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, schema());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let editor = cx.update(|window, cx| {
        let request = GraphQlRequest {
            id: ItemId::new(),
            name: String::from("Items"),
            url: String::from("https://items.example.test/graphql"),
            headers: Vec::new(),
            auth: Auth::None,
            query: String::from("query {\n  \n}"),
            variables: String::new(),
            operation_name: None,
            settings: None,
            extra: BTreeMap::new(),
        };
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

fn query_open(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> bool {
    editor.read_with(cx, |editor, cx| {
        editor
            .explorer()
            .read(cx)
            .rows()
            .iter()
            .any(|row| row.label().starts_with("item20"))
    })
}

fn selected_label(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Option<String> {
    editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        let index = explorer.selected_index()?;
        explorer.rows().get(index).map(ExplorerRow::label)
    })
}

fn press(cx: &mut VisualTestContext, key: &str) {
    press_key(cx, key);
    cx.run_until_parked();
    draw_window(cx);
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

/// Focus the tree and walk the selection down to the field `prefix`, scrolling the
/// list so Query's header is pinned.
fn scroll_into_query(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, prefix: &str) {
    cx.update(|window, cx| {
        let focus = editor.read(cx).explorer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    for _ in 0..QUERY_FIELDS + 5 {
        if selected_label(editor, cx).is_some_and(|label| label.starts_with(prefix)) {
            return;
        }
        press(cx, "down");
    }
    panic!("never selected {prefix}");
}

#[gpui::test]
fn test_query_folded_from_its_pinned_header_reopens_on_click(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx);
    scroll_into_query(&editor, cx, "item30");
    click(cx, EXPLORER_STICKY_SECTION_SELECTOR);
    assert!(!query_open(&editor, cx), "the pinned header folds Query");
    click(cx, "graphql-explorer-row-0");
    assert!(
        query_open(&editor, cx),
        "clicking the Query header reopens it"
    );
    click(cx, "graphql-explorer-row-0");
    assert!(!query_open(&editor, cx), "and folds it again");
}

#[gpui::test]
fn test_query_header_folds_and_unfolds_on_click_without_scrolling(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx);
    click(cx, "graphql-explorer-row-0");
    assert!(!query_open(&editor, cx), "a click folds Query");
    click(cx, "graphql-explorer-row-0");
    assert!(query_open(&editor, cx), "a second click reopens it");
}

#[gpui::test]
fn test_query_header_reopens_from_the_keyboard_after_a_scrolled_fold(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx);
    scroll_into_query(&editor, cx, "item30");
    click(cx, EXPLORER_STICKY_SECTION_SELECTOR);
    assert!(!query_open(&editor, cx));
    press(cx, "enter");
    assert!(query_open(&editor, cx), "Enter reopens Query");
    press(cx, "left");
    assert!(!query_open(&editor, cx), "Left folds it");
    press(cx, "right");
    assert!(query_open(&editor, cx), "Right reopens it");
}

#[gpui::test]
fn test_clicking_the_pinned_header_toggles_its_section_once(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx);
    scroll_into_query(&editor, cx, "item30");
    click(cx, EXPLORER_STICKY_SECTION_SELECTOR);
    assert!(
        !query_open(&editor, cx),
        "one click folds, it is not toggled twice"
    );
    assert!(
        cx.debug_bounds(EXPLORER_STICKY_SECTION_SELECTOR).is_none(),
        "a folded section at the top is not pinned again"
    );
}
