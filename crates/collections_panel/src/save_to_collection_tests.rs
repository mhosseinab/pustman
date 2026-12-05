//! The "Save to…" picker: it lists the workspace's collections and folders in tree
//! order, the arrows move its selection, Enter writes the request into the selected one
//! through the tree's write queue and tells the tab where it landed; an empty workspace
//! offers "New collection…" instead of an empty list. And the toolbar's New menu offers
//! New GraphQL Request.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use api_model::{Auth, Collection, Folder, GraphQlRequest, ItemId, Request};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use request_editor::save::{RequestFile, UntitledSave};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace_store::{Item, ItemBody};

use super::{
    SAVE_TO_CONFIRM_SELECTOR, SAVE_TO_EMPTY_SELECTOR, SAVE_TO_NEW_COLLECTION_SELECTOR,
    SaveToCollectionModal, Target,
};
use crate::crud::NEW_GRAPHQL_REQUEST_ENTRY;
use crate::tree::{CollectionsTree, NEW_MENU_BUTTON_ID, container_rows};

/// Make `root` a workspace folder: its `pustman.json`.
fn workspace_folder() -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Picker workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        directory.path().join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    directory
}

fn save(root: &Path, item: Item) -> PathBuf {
    workspace_store::save_item(root, &item).expect("the fixture item is written")
}

fn collection(name: &str, order: Vec<ItemId>) -> Collection {
    Collection {
        id: ItemId::new(),
        name: name.to_owned(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order,
        children: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// "Orders API" holding the folder "Drafts", and "Billing API" — written out of name
/// order, so the picker's order is the tree's, not the disk's.
fn two_collections(root: &Path) -> ItemId {
    let drafts = Folder {
        id: ItemId::new(),
        name: "Drafts".to_owned(),
        description: None,
        auth: Auth::Inherit,
        children: Vec::new(),
        order: Vec::new(),
        extra: BTreeMap::new(),
    };
    let drafts_id = drafts.id;
    let orders = collection("Orders API", vec![drafts_id]);
    let orders_file = save(
        root,
        Item {
            body: ItemBody::Collection(orders),
            dir: PathBuf::from("collections"),
            path: None,
        },
    );
    save(
        root,
        Item {
            body: ItemBody::Folder(drafts),
            dir: orders_file
                .parent()
                .expect("a collection file lives in its directory")
                .to_path_buf(),
            path: None,
        },
    );
    save(
        root,
        Item {
            body: ItemBody::Collection(collection("Billing API", Vec::new())),
            dir: PathBuf::from("collections"),
            path: None,
        },
    );
    drafts_id
}

fn graphql_request() -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: "Viewer".to_owned(),
        url: "https://graphql.example.test".to_owned(),
        headers: Vec::new(),
        auth: Auth::None,
        query: "{ viewer { id } }".to_owned(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

/// What the picker told the tab, in order.
#[derive(Default)]
struct Heard {
    queued: bool,
    landed: Option<Option<RequestFile>>,
    landed_before_queued: bool,
}

struct Opened<'a> {
    workspace: Entity<Workspace>,
    tree: Entity<CollectionsTree>,
    heard: Rc<RefCell<Heard>>,
    cx: &'a mut VisualTestContext,
}

/// A workspace window whose Collections panel shows `root`, with the picker open for
/// `request`.
fn open_picker<'a>(root: &Path, request: Request, cx: &'a mut TestAppContext) -> Opened<'a> {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        super::init(cx);
    });
    let read = || workspace_store::open(root).expect("the fixture workspace reads");
    let snapshot = read();
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let tree = cx.update(|window, cx| {
        let tree = cx.new(|cx| CollectionsTree::new_in_window(read(), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(tree.clone(), window, cx);
        });
        tree
    });
    let heard = Rc::new(RefCell::new(Heard::default()));
    let save = UntitledSave {
        request,
        queued: Box::new({
            let heard = heard.clone();
            move |_cx| heard.borrow_mut().queued = true
        }),
        landed: Box::new({
            let heard = heard.clone();
            move |placed, _cx| {
                let mut heard = heard.borrow_mut();
                heard.landed_before_queued = !heard.queued;
                heard.landed = Some(placed);
            }
        }),
    };
    let targets = container_rows(&snapshot)
        .into_iter()
        .filter_map(Target::of)
        .collect::<Vec<_>>();
    let weak = tree.downgrade();
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, move |_window, cx| {
                SaveToCollectionModal::new(weak, None, targets, save, cx)
            });
        });
    });
    cx.run_until_parked();
    draw_window(cx);
    Opened {
        workspace,
        tree,
        heard,
        cx,
    }
}

fn modal(opened: &Opened<'_>) -> Option<Entity<SaveToCollectionModal>> {
    opened.cx.read(|cx| {
        opened
            .workspace
            .read(cx)
            .modal_layer()
            .active_modal::<SaveToCollectionModal>()
    })
}

fn selected(opened: &Opened<'_>) -> Option<String> {
    let modal = modal(opened)?;
    opened
        .cx
        .read(|cx| modal.read(cx).selected_name().map(|name| name.to_string()))
}

#[gpui::test]
fn test_the_picker_lists_containers_in_tree_order_and_the_arrows_move_its_selection(
    cx: &mut TestAppContext,
) {
    let directory = workspace_folder();
    two_collections(directory.path());
    let opened = open_picker(directory.path(), Request::GraphQl(graphql_request()), cx);
    let names = {
        let modal = modal(&opened).expect("the picker is open");
        opened.cx.read(|cx| modal.read(cx).target_names())
    };
    assert_eq!(
        names,
        vec!["Billing API", "Orders API", "Drafts"],
        "every collection and folder, in the tree's order"
    );
    assert_eq!(selected(&opened).as_deref(), Some("Billing API"));
    opened.cx.simulate_keystrokes("down down");
    assert_eq!(selected(&opened).as_deref(), Some("Drafts"));
    opened.cx.simulate_keystrokes("down");
    assert_eq!(
        selected(&opened).as_deref(),
        Some("Drafts"),
        "the selection stops at the last target"
    );
    opened.cx.simulate_keystrokes("up");
    assert_eq!(selected(&opened).as_deref(), Some("Orders API"));
}

#[gpui::test]
fn test_enter_writes_the_request_into_the_selected_folder_and_tells_the_tab(
    cx: &mut TestAppContext,
) {
    let directory = workspace_folder();
    let drafts_id = two_collections(directory.path());
    let request = graphql_request();
    let opened = open_picker(directory.path(), Request::GraphQl(request.clone()), cx);
    opened.cx.simulate_keystrokes("down down enter");
    opened.cx.run_until_parked();
    draw_window(opened.cx);

    assert!(modal(&opened).is_none(), "Enter closes the picker");
    let heard = opened.heard.borrow();
    assert!(heard.queued, "the tab hears that its write is queued");
    assert!(
        !heard.landed_before_queued,
        "it hears the queue before the landing"
    );
    let file = heard
        .landed
        .clone()
        .flatten()
        .expect("the tab hears where its request landed");
    let path = file.item.path.clone().expect("the placement has a path");
    assert!(
        path.to_string_lossy().ends_with(".graphql.json"),
        "a GraphQL request lands as `.graphql.json`: {}",
        path.display()
    );
    let snapshot = workspace_store::open(directory.path()).expect("the workspace reads");
    let saved = snapshot
        .items
        .get(&request.id)
        .expect("the request is in the workspace under its own id");
    assert_eq!(saved.path.as_ref(), Some(&path));
    assert_eq!(
        saved.body,
        ItemBody::Request(Request::GraphQl(request.clone())),
        "the file holds the tab's draft, unchanged"
    );
    match snapshot.items.get(&drafts_id).map(|item| &item.body) {
        Some(ItemBody::Folder(folder)) => assert_eq!(
            folder.order,
            vec![request.id],
            "the picked folder orders the request"
        ),
        other => panic!("the folder is in the workspace: {other:?}"),
    }
    assert!(
        opened.cx.read(|cx| {
            opened
                .tree
                .read(cx)
                .snapshot
                .items
                .contains_key(&request.id)
        }),
        "the tree shows what the write landed"
    );
}

#[gpui::test]
fn test_an_empty_workspace_offers_new_collection_instead_of_a_list(cx: &mut TestAppContext) {
    let directory = workspace_folder();
    let opened = open_picker(directory.path(), Request::GraphQl(graphql_request()), cx);
    assert!(
        opened.cx.debug_bounds(SAVE_TO_EMPTY_SELECTOR).is_some(),
        "the empty state says there is no collection yet"
    );
    assert!(
        opened
            .cx
            .debug_bounds(SAVE_TO_NEW_COLLECTION_SELECTOR)
            .is_some(),
        "and offers New collection…"
    );
    assert!(
        opened.cx.debug_bounds(SAVE_TO_CONFIRM_SELECTOR).is_none(),
        "there is no Save with nowhere to save"
    );
    opened.cx.simulate_keystrokes("enter");
    opened.cx.run_until_parked();
    assert!(
        !opened.heard.borrow().queued,
        "Enter with no target writes nothing"
    );
}

#[gpui::test]
fn test_the_new_menu_offers_new_graphql_request(cx: &mut TestAppContext) {
    let directory = workspace_folder();
    two_collections(directory.path());
    let opened = open_picker(directory.path(), Request::GraphQl(graphql_request()), cx);
    // Close the picker; the panel's own toolbar is what this test is about.
    opened.cx.simulate_keystrokes("escape");
    opened.cx.run_until_parked();
    opened.cx.update(|window, cx| {
        opened.workspace.update(cx, |workspace, cx| {
            workspace
                .left_dock()
                .update(cx, |dock, cx| dock.set_open(true, cx));
            workspace.left_dock().update(cx, |dock, cx| {
                dock.activate_panel(crate::PANEL_ID, window, cx)
            });
        });
    });
    draw_window(opened.cx);
    let bounds = opened
        .cx
        .debug_bounds(NEW_MENU_BUTTON_ID)
        .expect("the New menu's chevron renders beside New");
    opened.cx.simulate_click(bounds.center(), Modifiers::none());
    opened.cx.run_until_parked();
    draw_window(opened.cx);
    assert!(
        opened.cx.debug_bounds(NEW_GRAPHQL_REQUEST_ENTRY).is_some(),
        "the New menu offers New GraphQL Request"
    );
}

#[gpui::test]
fn test_a_create_never_writes_an_id_that_already_has_a_file(cx: &mut TestAppContext) {
    let directory = workspace_folder();
    two_collections(directory.path());
    let request = graphql_request();
    // The request already lives in the workspace (a stale view offered the picker).
    let existing = save(
        directory.path(),
        Item {
            body: ItemBody::Request(Request::GraphQl(request.clone())),
            dir: PathBuf::from("collections"),
            path: None,
        },
    );
    let opened = open_picker(directory.path(), Request::GraphQl(request.clone()), cx);
    opened.cx.simulate_keystrokes("enter");
    opened.cx.run_until_parked();

    assert!(
        matches!(opened.heard.borrow().landed, Some(None)),
        "the tab hears that nothing landed"
    );
    let snapshot = workspace_store::open(directory.path()).expect("the workspace reads");
    let holders = snapshot
        .items
        .values()
        .filter(|item| item.id() == Some(request.id))
        .count();
    assert_eq!(holders, 1, "one file holds the id, as before");
    assert_eq!(
        snapshot
            .items
            .get(&request.id)
            .and_then(|item| item.path.clone()),
        Some(existing),
        "the existing file is the one"
    );
    assert!(
        snapshot.problems.is_empty(),
        "no duplicate-id problem in the workspace"
    );
}
