//! A watcher's snapshot can be read before a write lands and arrive after it
//! re-review). Such a stale snapshot never takes a save's placement back: a request just
//! saved through the picker saves to its file again (no second picker, no second file
//! with the same id); a GraphQL request the tree just created is not "gone". A GraphQL
//! file deleted behind the app's back — before any snapshot says so — is still never
//! written back. And two windows on two clones of one repository each save into their
//! own folder.
//!
//! Every test boots through the real `pustman::init_with_store` over an in-memory store
//! and opens temp folders through `WorkspaceOpen`.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Auth, Collection, GraphQlRequest, HttpRequest, ItemId, Method, Request};
use collections_panel::CollectionsTree;
use collections_panel::crud::NewGraphQlRequest as TreeNewGraphQlRequest;
use collections_panel::save_to_collection::SaveToCollectionModal;
use gpui::{
    AnyWindowHandle, Entity, Focusable, OperatingSystem, TestAppContext, VisualTestContext,
};
use pustman::StoreLocation;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use pustman_actions::workspace::NewRequest;
use request_editor::RequestEditor;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::save::gone_message;
use storage::LocalStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use workspace::{Item as _, Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody, WorkspaceSnapshot};

const REQUEST_NAME: &str = "Fetch orders";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    collection_dir: PathBuf,
    request_file: PathBuf,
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

fn fixture(workspace_id: ItemId, collection_id: ItemId, request: Option<Request>) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "Stale workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let collection = Collection {
        id: collection_id,
        name: "Orders".to_string(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: request.iter().filter_map(Request::id).collect(),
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
    let request_file = match request {
        Some(request) => workspace_store::save_item(
            &root,
            &Item {
                body: ItemBody::Request(request),
                dir: collection_dir.clone(),
                path: None,
            },
        )
        .expect("the request is written"),
        None => PathBuf::new(),
    };
    Fixture {
        collection_dir: root.join(collection_dir),
        _directory: directory,
        root,
        request_file,
    }
}

fn init(cx: &mut TestAppContext) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(store)));
}

fn boot(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    init(cx);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    (workspace, cx)
}

fn opener(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<WorkspaceOpen> {
    cx.read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state")
}

fn open_folder(cx: &mut VisualTestContext, workspace: &Entity<Workspace>, root: &Path) {
    let opener = opener(workspace, cx);
    let root = root.to_path_buf();
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.open_folder(root, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

/// A watcher's re-read landing in the window — fresh or stale, whichever it is given.
fn land_snapshot(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    snapshot: WorkspaceSnapshot,
) {
    let opener = opener(workspace, cx);
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.set_snapshot(snapshot, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn read_snapshot(root: &Path) -> WorkspaceSnapshot {
    workspace_store::open(root).expect("the workspace reads")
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

fn save(cx: &mut VisualTestContext) {
    let keys = if cx.read(|cx| cx.platform_info().os) == OperatingSystem::Mac {
        "cmd-s"
    } else {
        "ctrl-s"
    };
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    draw_window(cx);
}

fn picker_open(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> bool {
    cx.read(|cx| {
        workspace
            .read(cx)
            .modal_layer()
            .active_modal::<SaveToCollectionModal>()
            .is_some()
    })
}

fn files_ending(dir: &Path, suffix: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("the directory reads")
        .map(|entry| entry.expect("the entry reads").path())
        .filter(|path| path.to_string_lossy().ends_with(suffix))
        .collect();
    files.sort();
    files
}

#[gpui::test]
fn test_a_stale_snapshot_after_a_picker_save_does_not_bring_the_picker_back(
    cx: &mut TestAppContext,
) {
    let fixture = fixture(ItemId::new(), ItemId::new(), None);
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    // What a watcher read that started before the save holds: no request yet.
    let before_the_save = read_snapshot(&fixture.root);
    cx.dispatch_action(NewRequest);
    cx.run_until_parked();
    let editor = active_tab::<RequestEditor>(&workspace, cx).expect("a request tab opens");
    cx.simulate_input("https://api.example.test/pets");
    save(cx);
    assert!(picker_open(&workspace, cx), "the first save asks where");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let written = files_ending(&fixture.collection_dir, ".request.json");
    assert_eq!(written.len(), 1, "the picker wrote one file");

    // The stale read lands after the save.
    land_snapshot(cx, &workspace, before_the_save);
    cx.simulate_input("/v2");
    save(cx);

    assert!(
        !picker_open(&workspace, cx),
        "the saved tab still knows its file: no second picker"
    );
    assert_eq!(
        files_ending(&fixture.collection_dir, ".request.json"),
        written,
        "no second file with the same id"
    );
    let text = std::fs::read_to_string(&written[0]).expect("the file reads");
    assert!(
        text.contains("/pets/v2"),
        "the second save landed in the file"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the tab is clean"
    );
}

#[gpui::test]
fn test_a_stale_snapshot_does_not_flag_a_tree_created_graphql_tab_as_gone(cx: &mut TestAppContext) {
    let fixture = fixture(ItemId::new(), ItemId::new(), None);
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    let before_the_create = read_snapshot(&fixture.root);
    let tree = cx
        .read(|cx| {
            workspace
                .read(cx)
                .left_dock()
                .read(cx)
                .panels()
                .iter()
                .find_map(|panel| panel.to_any_view().downcast::<CollectionsTree>().ok())
        })
        .expect("the window has the Collections panel");
    let focus = cx.read(|cx| tree.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
    cx.simulate_keystrokes("down");
    cx.dispatch_action(TreeNewGraphQlRequest);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("the created request opens");
    let created = files_ending(&fixture.collection_dir, ".graphql.json");
    assert_eq!(created.len(), 1);

    // The watcher's fresh read, then a stale one that started before the create.
    land_snapshot(cx, &workspace, read_snapshot(&fixture.root));
    land_snapshot(cx, &workspace, before_the_create);
    cx.simulate_input("https://graphql.example.test/created");
    save(cx);

    assert!(
        !cx.read(|cx| editor.read(cx).file_gone()),
        "a stale snapshot is not a delete"
    );
    assert!(
        !picker_open(&workspace, cx),
        "no picker for a request with a file"
    );
    let text = std::fs::read_to_string(&created[0]).expect("the file reads");
    assert!(
        text.contains("https://graphql.example.test/created"),
        "the save landed in the created file"
    );
    assert_eq!(
        files_ending(&fixture.collection_dir, ".graphql.json"),
        created
    );
}

#[gpui::test]
fn test_a_graphql_file_deleted_before_any_snapshot_says_so_is_not_written_back(
    cx: &mut TestAppContext,
) {
    let fixture = fixture(
        ItemId::new(),
        ItemId::new(),
        Some(graphql_request(ItemId::new())),
    );
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_input("/edited");

    // Deleted behind the app's back; the snapshot the window holds still lists it.
    std::fs::remove_file(fixture.root.join(&fixture.request_file)).expect("the file is deleted");
    save(cx);

    assert!(
        !fixture.root.join(&fixture.request_file).exists(),
        "the save does not resurrect the deleted file"
    );
    assert!(cx.read(|cx| editor.read(cx).file_gone()), "the tab knows");
    let selector: &'static str = toast_message_selector(&gone_message(REQUEST_NAME)).leak();
    assert!(cx.debug_bounds(selector).is_some(), "and says so");
}

/// One window of the two-window test: its own context over the shared app.
fn window_on(cx: &mut TestAppContext, root: &Path) -> (Entity<Workspace>, VisualTestContext) {
    let handle = cx.add_window(Workspace::new);
    let workspace = handle.root(cx).expect("the window's root is its workspace");
    let any: AnyWindowHandle = handle.into();
    let mut window = VisualTestContext::from_window(any, cx);
    window.run_until_parked();
    open_folder(&mut window, &workspace, root);
    (workspace, window)
}

fn edit_and_save(workspace: &Entity<Workspace>, window: &mut VisualTestContext, suffix: &str) {
    window.update(|window, _cx| window.activate_window());
    open_request(window);
    active_tab::<RequestEditor>(workspace, window).expect("the request opens");
    window.simulate_keystrokes("end");
    window.simulate_input(suffix);
    save(window);
}

#[gpui::test]
fn test_two_windows_on_two_clones_each_save_into_their_own_folder(cx: &mut TestAppContext) {
    let (workspace_id, collection_id, request_id) = (ItemId::new(), ItemId::new(), ItemId::new());
    let first = fixture(workspace_id, collection_id, Some(http_request(request_id)));
    let second = fixture(workspace_id, collection_id, Some(http_request(request_id)));
    init(cx);
    let (first_workspace, mut first_window) = window_on(cx, &first.root);
    let (second_workspace, mut second_window) = window_on(cx, &second.root);

    edit_and_save(&second_workspace, &mut second_window, "/second");
    edit_and_save(&first_workspace, &mut first_window, "/first");

    let first_text =
        std::fs::read_to_string(first.root.join(&first.request_file)).expect("the file reads");
    let second_text =
        std::fs::read_to_string(second.root.join(&second.request_file)).expect("the file reads");
    assert!(
        first_text.contains("/orders/first") && !first_text.contains("/second"),
        "the first window saved into the first clone only: {first_text}"
    );
    assert!(
        second_text.contains("/orders/second") && !second_text.contains("/first"),
        "the second window saved into the second clone only: {second_text}"
    );
}

#[gpui::test]
fn test_a_graphql_tab_whose_window_switches_workspace_is_offered_the_picker(
    cx: &mut TestAppContext,
) {
    let first = fixture(
        ItemId::new(),
        ItemId::new(),
        Some(graphql_request(ItemId::new())),
    );
    let second = fixture(ItemId::new(), ItemId::new(), None);
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &first.root);
    open_request(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("the request opens");
    open_folder(cx, &workspace, &second.root);
    let focus = cx.read(|cx| editor.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    save(cx);

    assert!(
        !cx.read(|cx| editor.read(cx).file_gone()),
        "leaving a folder is not losing the file"
    );
    assert!(
        picker_open(&workspace, cx),
        "the new folder has no file for it: Save asks where, like an HTTP tab"
    );
}
