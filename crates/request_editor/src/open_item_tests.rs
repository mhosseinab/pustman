//! Opening a saved request by kind: HTTP goes through the registry to a
//! [`RequestEditor`] tab, a kind with a registered opener gets its own editor, a kind
//! with none is refused with an error naming it, and a request already open is focused
//! rather than opened twice. Everything runs against a real [`Workspace`] window.

use api_model::{GraphQlRequest, HttpRequest, ItemId, Request};
use gpui::{Entity, EntityId, Focusable, TestAppContext, VisualTestContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::{Item, Workspace};

use crate::RequestEditor;
use crate::open_item::{OpenItemError, RequestKind, open_item, register_opener};

fn workspace_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    (workspace, cx)
}

fn http_request(name: &str) -> HttpRequest {
    serde_json::from_value(serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": name,
        "method": "GET",
        "url": "https://api.example.test/users",
    }))
    .expect("the fixture request decodes")
}

fn graphql_request(name: &str) -> GraphQlRequest {
    serde_json::from_value(serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": name,
        "url": "https://api.example.test/graphql",
    }))
    .expect("the fixture GraphQL request decodes")
}

fn pane_items(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<EntityId> {
    cx.read(|cx| workspace.read(cx).center_pane().read(cx).item_ids())
}

fn active_item_id(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<EntityId> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .map(|item| item.entity_id())
    })
}

fn open(request: Request, cx: &mut VisualTestContext) -> Result<(), OpenItemError> {
    let result = cx.update(|window, cx| open_item(request, window, cx));
    cx.run_until_parked();
    draw_window(cx);
    result
}

/// A stand-in editor for a kind whose real editor lands in a later change.
struct GraphQlStubEditor {
    name: SharedString,
}

impl Render for GraphQlStubEditor {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child(self.name.clone())
    }
}

impl Item for GraphQlStubEditor {
    fn tab_title(&self, _cx: &App) -> SharedString {
        self.name.clone()
    }
}

fn open_graphql_stub(
    request: Request,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), OpenItemError> {
    let Request::GraphQl(graphql) = request else {
        return Err(OpenItemError::UnknownKind(request.type_tag().to_string()));
    };
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        return Err(OpenItemError::NoWorkspace);
    };
    let editor = cx.new(|_| GraphQlStubEditor {
        name: graphql.name.into(),
    });
    let pane = workspace.read(cx).center_pane().clone();
    pane.update(cx, |pane, cx| pane.add_tab_item(editor, cx));
    Ok(())
}

#[gpui::test]
fn http_item_opens_through_registry(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let before = pane_items(&workspace, cx);

    let result = open(Request::Http(http_request("Get user")), cx);

    assert!(result.is_ok(), "HTTP opens: {result:?}");
    let after = pane_items(&workspace, cx);
    assert_eq!(after.len(), before.len() + 1, "one new tab");
    let active_is_editor = cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .map(|item| item.to_any_view().downcast::<RequestEditor>().is_ok())
    });
    assert_eq!(
        active_is_editor,
        Some(true),
        "the new tab is a request editor"
    );
}

#[gpui::test]
fn unregistered_kind_reports_an_error_naming_it(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let before = pane_items(&workspace, cx);

    let unsupported = open(
        Request::Unsupported(serde_json::json!({ "type": "mqtt", "name": "Sensors" })),
        cx,
    )
    .expect_err("an unmodelled kind has no opener");
    assert!(
        unsupported.to_string().contains("mqtt"),
        "the message names the raw kind: {unsupported}"
    );
    assert_eq!(pane_items(&workspace, cx), before, "nothing opens");
}

#[gpui::test]
fn registered_kind_opens_its_editor(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    cx.update(|_, cx| register_opener(RequestKind::GraphQl, open_graphql_stub, cx));
    let before = pane_items(&workspace, cx);

    let result = open(Request::GraphQl(graphql_request("Countries")), cx);

    assert!(result.is_ok(), "the registered opener runs: {result:?}");
    assert_eq!(pane_items(&workspace, cx).len(), before.len() + 1);
    let title = cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .map(|item| item.tab_title(cx))
    });
    assert_eq!(title.as_deref(), Some("Countries"));
}

#[gpui::test]
fn reopening_focuses_existing_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let first = http_request("Get user");
    let second = http_request("Create user");

    open(Request::Http(first.clone()), cx).expect("first opens");
    let first_tab = active_item_id(&workspace, cx);
    open(Request::Http(second), cx).expect("second opens");
    let count = pane_items(&workspace, cx).len();
    assert_ne!(active_item_id(&workspace, cx), first_tab);

    open(Request::Http(first), cx).expect("reopen focuses");

    assert_eq!(pane_items(&workspace, cx).len(), count, "no second tab");
    assert_eq!(
        active_item_id(&workspace, cx),
        first_tab,
        "its tab is active"
    );
    let editor = cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .and_then(|item| item.to_any_view().downcast::<RequestEditor>().ok())
    });
    let editor = editor.expect("the active tab is the request editor");
    let focused = cx.update(|window, cx| {
        editor
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    });
    assert!(focused, "the reopened tab holds keyboard focus");
}
