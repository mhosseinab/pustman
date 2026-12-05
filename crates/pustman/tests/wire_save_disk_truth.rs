//! A save writes where the disk holds the request now: an
//! external move into another folder, an external rename, a delete in the tree, and a
//! tree rename queued while Save is pressed all end with the request in exactly one file
//! — the one the workspace holds — or, for a delete, in none, with the tab saying so.
//!
//! Every test boots through the real `pustman::init_with_store` over an in-memory store,
//! opens temp folders through `WorkspaceOpen` and drives the app with its real keymap.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Auth, Collection, Folder, GraphQlRequest, HttpRequest, ItemId, Method, Request};
use collections_panel::CollectionsTree;
use gpui::{
    Entity, Focusable, Keystroke, Modifiers, OperatingSystem, TestAppContext, VisualTestContext,
};
use pustman::StoreLocation;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use request_editor::RequestEditor;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::save::gone_message;
use storage::LocalStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const REQUEST_NAME: &str = "Fetch orders";
const RENAMED: &str = "List orders";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    request_id: ItemId,
    /// The request's file, relative to `root`.
    request_file: PathBuf,
    /// The "Archive" folder's own directory, relative to `root`.
    archive_dir: PathBuf,
}

fn http_request(id: ItemId) -> Request {
    Request::Http(HttpRequest {
        id,
        name: REQUEST_NAME.to_string(),
        method: Method::Get,
        url: "https://api.example.test/orders".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: api_model::Body::None,
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    })
}

fn graphql_request(id: ItemId) -> Request {
    Request::GraphQl(GraphQlRequest {
        id,
        name: REQUEST_NAME.to_string(),
        url: "https://graphql.example.test/orders".to_string(),
        headers: Vec::new(),
        auth: Auth::Inherit,
        query: "{ orders { id } }".to_string(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    })
}

/// A workspace: collection "Orders" holding `request` and an empty folder "Archive".
fn fixture(request: Request) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Disk truth workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let request_id = request.id().expect("the fixture request has an id");
    let archive = Folder {
        id: ItemId::new(),
        name: "Archive".to_string(),
        description: None,
        auth: Auth::Inherit,
        children: Vec::new(),
        order: Vec::new(),
        extra: BTreeMap::new(),
    };
    let collection = Collection {
        id: ItemId::new(),
        name: "Orders".to_string(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: vec![request_id, archive.id],
        children: Vec::new(),
        extra: BTreeMap::new(),
    };
    let collection_file = workspace_store::save_item(
        &root,
        &Item {
            body: ItemBody::Collection(collection),
            dir: PathBuf::from("collections"),
            path: None,
        },
    )
    .expect("the collection is written");
    let collection_dir = collection_file
        .parent()
        .expect("a collection file lives in its own directory")
        .to_path_buf();
    let archive_file = workspace_store::save_item(
        &root,
        &Item {
            body: ItemBody::Folder(archive),
            dir: collection_dir.clone(),
            path: None,
        },
    )
    .expect("the folder is written");
    let request_file = workspace_store::save_item(
        &root,
        &Item {
            body: ItemBody::Request(request),
            dir: collection_dir,
            path: None,
        },
    )
    .expect("the request is written");
    Fixture {
        _directory: directory,
        root,
        request_id,
        request_file,
        archive_dir: archive_file
            .parent()
            .expect("a folder file lives in its own directory")
            .to_path_buf(),
    }
}

fn boot(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(store)));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    (workspace, cx)
}

fn open_folder(cx: &mut VisualTestContext, workspace: &Entity<Workspace>, root: &Path) {
    let opener = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = root.to_path_buf();
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.open_folder(root, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn open_request(cx: &mut VisualTestContext) {
    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(REQUEST_NAME);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
}

fn active_tab<V: 'static>(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<V>> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<V>().ok())
        })
    })
}

fn save_keys(cx: &VisualTestContext) -> &'static str {
    if cx.read(|cx| cx.platform_info().os) == OperatingSystem::Mac {
        "cmd-s"
    } else {
        "ctrl-s"
    }
}

fn save(cx: &mut VisualTestContext) {
    let keys = save_keys(cx);
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    draw_window(cx);
}

/// One keystroke without running the executor afterwards (`save_order_tests`' `press`).
fn press(cx: &mut VisualTestContext, keystroke: &str) {
    let os = cx.read(|cx| cx.platform_info().os);
    let keystroke = Keystroke::parse_with_os(keystroke, os).expect("the keystroke parses");
    cx.update(|window, cx| {
        window.dispatch_keystroke(keystroke, cx);
    });
}

fn tree(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<CollectionsTree> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .left_dock()
            .read(cx)
            .panels()
            .iter()
            .find_map(|panel| panel.to_any_view().downcast::<CollectionsTree>().ok())
    })
    .expect("the window has the Collections panel")
}

/// Put the keyboard on the tree with the request's row selected: the collection, open
/// it, then its first child — the request.
fn select_request_row(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    let tree = tree(workspace, cx);
    let focus = cx.read(|cx| tree.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
    cx.simulate_keystrokes("down right down");
    draw_window(cx);
}

fn focus_tab<V: Focusable>(editor: &Entity<V>, cx: &mut VisualTestContext) {
    let focus = cx.read(|cx| editor.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
}

/// Every file under `root` holding the request id.
fn files_holding(root: &Path, id: ItemId) -> Vec<PathBuf> {
    let snapshot = workspace_store::open(root).expect("the workspace reads");
    let mut holders: Vec<PathBuf> = snapshot
        .items
        .values()
        .filter(|item| item.id() == Some(id))
        .filter_map(|item| item.path.clone())
        .collect();
    holders.extend(snapshot.problems.iter().map(|problem| problem.path.clone()));
    holders
}

#[gpui::test]
fn test_an_http_save_after_an_external_move_writes_only_the_moved_file(cx: &mut TestAppContext) {
    let fixture = fixture(http_request(ItemId::new()));
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    active_tab::<RequestEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_keystrokes("end");
    cx.simulate_input("/moved");
    cx.run_until_parked();

    // A file manager moves the request into the Archive folder.
    let file_name = fixture
        .request_file
        .file_name()
        .expect("the request file has a name");
    let moved = fixture.archive_dir.join(file_name);
    std::fs::rename(
        fixture.root.join(&fixture.request_file),
        fixture.root.join(&moved),
    )
    .expect("the file moves");
    save(cx);

    assert!(
        !fixture.root.join(&fixture.request_file).exists(),
        "nothing is written back into the old folder"
    );
    assert_eq!(
        files_holding(&fixture.root, fixture.request_id),
        vec![moved.clone()],
        "exactly one file holds the request: the moved one"
    );
    let text = std::fs::read_to_string(fixture.root.join(&moved)).expect("the moved file reads");
    assert!(
        text.contains("/orders/moved"),
        "the save landed in the moved file"
    );
}

#[gpui::test]
fn test_a_graphql_save_after_an_external_rename_writes_the_renamed_file(cx: &mut TestAppContext) {
    let fixture = fixture(graphql_request(ItemId::new()));
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_input("/renamed");
    cx.run_until_parked();

    // A teammate renamed it; the pull renames the request and its file.
    let snapshot = workspace_store::open(&fixture.root).expect("the workspace reads");
    let mut item = snapshot
        .items
        .get(&fixture.request_id)
        .cloned()
        .expect("the request is on disk");
    item.set_name(RENAMED);
    let renamed = workspace_store::save_item(&fixture.root, &item).expect("the rename lands");
    assert_ne!(renamed, fixture.request_file, "the rename moved the file");
    save(cx);

    assert!(
        !cx.read(|cx| editor.read(cx).file_gone()),
        "a renamed file is not a gone one"
    );
    assert_eq!(
        files_holding(&fixture.root, fixture.request_id),
        vec![renamed.clone()],
        "exactly one file holds the request: the renamed one"
    );
    let text = std::fs::read_to_string(fixture.root.join(&renamed)).expect("the file reads");
    assert!(
        text.contains("/orders/renamed"),
        "the save landed in the renamed file"
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().name.clone()),
        RENAMED,
        "the tab takes the name the file has now"
    );
}

/// Delete the request in the tree: its row, Delete, and the confirm dialog's Delete.
fn delete_in_tree(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    select_request_row(workspace, cx);
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    draw_window(cx);
    let confirm = cx
        .debug_bounds("crud-delete-confirm")
        .expect("the delete asks for confirmation");
    cx.simulate_click(confirm.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn assert_gone_after_save(fixture: &Fixture, cx: &mut VisualTestContext) {
    assert!(
        files_holding(&fixture.root, fixture.request_id).is_empty(),
        "the save writes nothing back"
    );
    let selector: &'static str = toast_message_selector(&gone_message(REQUEST_NAME)).leak();
    assert!(
        cx.debug_bounds(selector).is_some(),
        "the save says the file is no longer on disk"
    );
}

#[gpui::test]
fn test_an_http_save_after_a_tree_delete_writes_nothing_and_says_so(cx: &mut TestAppContext) {
    let fixture = fixture(http_request(ItemId::new()));
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    let editor = active_tab::<RequestEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_keystrokes("end");
    cx.simulate_input("/deleted");
    cx.run_until_parked();

    delete_in_tree(&workspace, cx);
    assert!(
        files_holding(&fixture.root, fixture.request_id).is_empty(),
        "the tree deleted the request"
    );
    focus_tab(&editor, cx);
    save(cx);

    assert_gone_after_save(&fixture, cx);
    assert!(
        cx.read(|cx| editor.read(cx).file_gone().is_some()),
        "the tab is flagged"
    );
}

#[gpui::test]
fn test_a_graphql_save_after_a_tree_delete_writes_nothing_and_says_so(cx: &mut TestAppContext) {
    let fixture = fixture(graphql_request(ItemId::new()));
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_input("/deleted");
    cx.run_until_parked();

    delete_in_tree(&workspace, cx);
    focus_tab(&editor, cx);
    save(cx);

    assert_gone_after_save(&fixture, cx);
    assert!(
        cx.read(|cx| editor.read(cx).file_gone()),
        "the tab is flagged"
    );
}

#[gpui::test(iterations = 20)]
fn test_a_tree_rename_queued_while_save_is_pressed_leaves_one_file_at_the_new_path(
    cx: &mut TestAppContext,
) {
    let fixture = fixture(http_request(ItemId::new()));
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    let editor = active_tab::<RequestEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_keystrokes("end");
    cx.simulate_input("/both");
    cx.run_until_parked();

    // Rename the row in the tree, and Save in the tab before the rename has landed.
    select_request_row(&workspace, cx);
    cx.simulate_keystrokes("f2");
    cx.run_until_parked();
    // The field preselects its text on a next frame a test window never pumps; the
    // platform select-all does it instead (`crud_tests`' rename).
    draw_window(cx);
    cx.run_until_parked();
    let select_all = if cx.read(|cx| cx.platform_info().os) == OperatingSystem::Mac {
        "cmd-a"
    } else {
        "ctrl-a"
    };
    cx.simulate_keystrokes(select_all);
    cx.simulate_input(RENAMED);
    press(cx, "enter");
    focus_tab(&editor, cx);
    let keys = save_keys(cx);
    press(cx, keys);
    cx.run_until_parked();
    draw_window(cx);

    let holders = files_holding(&fixture.root, fixture.request_id);
    assert_eq!(holders.len(), 1, "one file holds the request: {holders:?}");
    let path = holders.first().expect("one holder").clone();
    assert_eq!(
        path.file_name().and_then(|name| name.to_str()),
        Some("list-orders.request.json"),
        "the file is at the renamed path: {}",
        path.display()
    );
    let text = std::fs::read_to_string(fixture.root.join(&path)).expect("the file reads");
    assert!(text.contains(RENAMED), "the rename stands");
    assert!(
        text.contains("/orders/both"),
        "and the save's edit is in it"
    );
}
