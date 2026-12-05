//! Quick open over open tabs: every open request tab is listed, saved or not and
//! whatever its kind, most recently used first; choosing one activates that tab instead
//! of opening a second; and with nothing at all to list the picker opens on its empty
//! state — never a toast in place of the search.

use std::collections::BTreeMap;

use api_model::{Auth, Body, GraphQlRequest, HttpRequest, ItemId, Method};
use gpui::{AppContext, Entity, EntityId, OperatingSystem, TestAppContext, VisualTestContext};
use request_editor::RequestEditor;
use request_editor::graphql_editor::GraphQlEditor;
use ui::test_support::{draw_window, init_test, press_key};
use workspace::{ItemHandle, Workspace};

use crate::picker::{PICKER_EMPTY_SELECTOR, Picker};
use crate::quick_open::{QuickOpenDelegate, QuickOpenTarget, empty_message};

fn quick_open_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        crate::init(cx);
        workspace::init(cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    (workspace, cx)
}

fn toggle_keys(cx: &VisualTestContext) -> &'static str {
    if cx.read(|cx| cx.platform_info().os) == OperatingSystem::Mac {
        "cmd-p"
    } else {
        "ctrl-p"
    }
}

fn open_quick_open(cx: &mut VisualTestContext) {
    press_key(cx, toggle_keys(cx));
    cx.run_until_parked();
    draw_window(cx);
}

fn http_request(name: &str, url: &str) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: name.to_owned(),
        method: Method::Get,
        url: url.to_owned(),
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

/// Open an unsaved HTTP draft in a new tab, the way `NewTab` does; returns its entity.
fn open_http_tab(
    workspace: &Entity<Workspace>,
    name: &str,
    url: &str,
    cx: &mut VisualTestContext,
) -> EntityId {
    let entity_id = cx.update(|window, cx| {
        let editor = cx.new(|cx| RequestEditor::new(http_request(name, url), window, cx));
        let pane = workspace.read(cx).center_pane().clone();
        pane.update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        editor.entity_id()
    });
    cx.run_until_parked();
    draw_window(cx);
    entity_id
}

/// Open an unsaved GraphQL draft in a new tab; returns its entity.
fn open_graphql_tab(
    workspace: &Entity<Workspace>,
    url: &str,
    cx: &mut VisualTestContext,
) -> EntityId {
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: "Untitled GraphQL Request".to_owned(),
        url: url.to_owned(),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::new(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let entity_id = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        let pane = workspace.read(cx).center_pane().clone();
        pane.update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        editor.entity_id()
    });
    cx.run_until_parked();
    draw_window(cx);
    entity_id
}

fn picker(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Option<Entity<Picker<QuickOpenDelegate>>> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, _| {
            workspace
                .modal_layer()
                .active_modal::<Picker<QuickOpenDelegate>>()
        })
    })
}

/// The open picker's rows: target, badge, title and secondary text.
fn rows(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Vec<(QuickOpenTarget, String, String, String)> {
    let picker = picker(workspace, cx).expect("quick open is open");
    cx.read(|cx| {
        picker.read_with(cx, |picker, _| {
            picker
                .delegate()
                .listed()
                .into_iter()
                .map(|entry| {
                    (
                        entry.target,
                        entry.method.clone(),
                        entry.display.clone(),
                        entry.detail.clone(),
                    )
                })
                .collect()
        })
    })
}

fn pane_state(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> (usize, Option<EntityId>) {
    cx.read(|cx| {
        let pane = workspace.read(cx).center_pane().read(cx);
        (
            pane.item_ids().len(),
            pane.active_item().map(ItemHandle::entity_id),
        )
    })
}

fn toast_count(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| workspace.read_with(cx, |workspace, cx| workspace.toasts().read(cx).len()))
}

#[gpui::test]
fn test_unsaved_open_tabs_of_every_kind_are_listed_with_their_urls(cx: &mut TestAppContext) {
    let (workspace, cx) = quick_open_window(cx);
    let graphql_one = open_graphql_tab(&workspace, "https://api.example.test/graphql", cx);
    let graphql_two = open_graphql_tab(&workspace, "", cx);
    let http = open_http_tab(
        &workspace,
        "Untitled Request",
        "https://example.test/users",
        cx,
    );

    open_quick_open(cx);

    assert_eq!(
        rows(&workspace, cx),
        vec![
            (
                QuickOpenTarget::Tab(http),
                "GET".to_owned(),
                "Untitled Request".to_owned(),
                "Open tab · unsaved · https://example.test/users".to_owned(),
            ),
            (
                QuickOpenTarget::Tab(graphql_two),
                "GraphQL".to_owned(),
                "Untitled GraphQL Request".to_owned(),
                "Open tab · unsaved · no URL".to_owned(),
            ),
            (
                QuickOpenTarget::Tab(graphql_one),
                "GraphQL".to_owned(),
                "Untitled GraphQL Request".to_owned(),
                "Open tab · unsaved · https://api.example.test/graphql".to_owned(),
            ),
        ],
        "every unsaved tab is listed, newest first, its URL telling same-named drafts apart"
    );
    assert_eq!(
        toast_count(&workspace, cx),
        0,
        "no toast stands in for the search"
    );
}

#[gpui::test]
fn test_open_tabs_are_listed_most_recently_used_first(cx: &mut TestAppContext) {
    let (workspace, cx) = quick_open_window(cx);
    let first = open_http_tab(&workspace, "First", "https://example.test/1", cx);
    let second = open_http_tab(&workspace, "Second", "https://example.test/2", cx);
    let third = open_http_tab(&workspace, "Third", "https://example.test/3", cx);
    cx.update(|_, cx| {
        let pane = workspace.read(cx).center_pane().clone();
        pane.update(cx, |pane, cx| pane.set_active_index(0, cx));
    });
    cx.run_until_parked();

    open_quick_open(cx);

    let order: Vec<QuickOpenTarget> = rows(&workspace, cx).into_iter().map(|row| row.0).collect();
    assert_eq!(
        order,
        vec![
            QuickOpenTarget::Tab(first),
            QuickOpenTarget::Tab(third),
            QuickOpenTarget::Tab(second),
        ],
        "the tab used last comes first, then the others by when they were last used"
    );
}

#[gpui::test]
fn test_choosing_an_unsaved_tab_activates_it_without_a_new_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = quick_open_window(cx);
    let wanted = open_http_tab(
        &workspace,
        "Untitled Request",
        "https://example.test/wanted",
        cx,
    );
    let other = open_http_tab(
        &workspace,
        "Untitled Request",
        "https://example.test/other",
        cx,
    );
    assert_eq!(pane_state(&workspace, cx), (2, Some(other)));

    open_quick_open(cx);
    cx.simulate_input("wanted");
    draw_window(cx);
    press_key(cx, "enter");
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        pane_state(&workspace, cx),
        (2, Some(wanted)),
        "the chosen tab is activated and no tab is added"
    );
    assert!(
        picker(&workspace, cx).is_none(),
        "quick open closes after the choice"
    );
}

#[gpui::test]
fn test_nothing_to_list_opens_the_picker_on_its_empty_state_without_a_toast(
    cx: &mut TestAppContext,
) {
    let (workspace, cx) = quick_open_window(cx);

    open_quick_open(cx);

    let picker = picker(&workspace, cx).expect("quick open always opens");
    let expected = cx.read(empty_message);
    let shown = cx.read(|cx| {
        picker.read_with(cx, |picker, _| {
            crate::picker::PickerDelegate::empty_message(picker.delegate())
        })
    });
    assert_eq!(shown.as_ref(), expected.as_str());
    assert!(
        expected.starts_with("No requests yet. Create one with"),
        "the empty state says how to make a request: {expected}"
    );
    assert!(
        cx.debug_bounds(PICKER_EMPTY_SELECTOR).is_some(),
        "the empty state is drawn inside the picker"
    );
    assert_eq!(
        toast_count(&workspace, cx),
        0,
        "no toast replaces the picker"
    );
}
