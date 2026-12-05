//! Where a save lands: a request read when its workspace opens saves to
//! that file; two folders holding the same ids each save into their own root; a GraphQL
//! request deleted on disk is never written back as an orphan; a create that fails
//! leaves the tab untitled and dirty, and the next Save asks again; and a Save pressed
//! while the picked write is still queued starts neither a second picker nor a second
//! file.
//!
//! Every test boots through the real `pustman::init_with_store` over an in-memory store,
//! opens temp folders through `WorkspaceOpen` and drives the app with its real keymap.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Auth, Collection, GraphQlRequest, HttpRequest, ItemId, Method, Request};
use collections_panel::save_to_collection::SaveToCollectionModal;
use gpui::{Entity, Keystroke, OperatingSystem, TestAppContext, VisualTestContext};
use pustman::StoreLocation;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use pustman_actions::workspace::NewGraphQlRequest;
use request_editor::RequestEditor;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::save::{file_for, gone_message};
use storage::LocalStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use workspace::{Item as _, Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const REQUEST_NAME: &str = "Fetch orders";
const HTTP_URL: &str = "https://api.example.test/orders";
const GRAPHQL_URL: &str = "https://graphql.example.test/orders";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    /// The request's file, relative to `root` (empty for a workspace without one).
    request_file: PathBuf,
    collection_dir: PathBuf,
}

fn http_request(id: ItemId) -> Request {
    Request::Http(HttpRequest {
        id,
        name: REQUEST_NAME.to_string(),
        method: Method::Get,
        url: HTTP_URL.to_string(),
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
        url: GRAPHQL_URL.to_string(),
        headers: Vec::new(),
        auth: Auth::Inherit,
        query: "{ orders { id } }".to_string(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    })
}

/// A workspace with one collection holding `request` (or nothing). `workspace_id` and
/// `collection_id` are passed in so two folders can be byte-for-byte clones.
fn fixture(workspace_id: ItemId, collection_id: ItemId, request: Option<Request>) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "Targets workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let order = request.iter().filter_map(|request| request.id()).collect();
    let collection = Collection {
        id: collection_id,
        name: "Orders".to_string(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order,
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

/// What the watcher does after a change on disk: re-read the folder into the window.
fn reread(cx: &mut VisualTestContext, workspace: &Entity<Workspace>, root: &Path) {
    let opener = opener(workspace, cx);
    let snapshot = workspace_store::open(root).expect("the workspace reads");
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.set_snapshot(snapshot, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

/// Open the folder's request through quick open, as a user does.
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

/// One keystroke without running the executor afterwards: a write queued by an earlier
/// key stays in flight (`save_order_tests`' `press`).
fn press(cx: &mut VisualTestContext, keystroke: &str) {
    let os = cx.read(|cx| cx.platform_info().os);
    let keystroke = Keystroke::parse_with_os(keystroke, os).expect("the keystroke parses");
    cx.update(|window, cx| {
        window.dispatch_keystroke(keystroke, cx);
    });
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

fn read(root: &Path, file: &Path) -> String {
    std::fs::read_to_string(root.join(file)).expect("the request file reads")
}

fn graphql_files(dir: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.expect("the entry reads").path())
            .filter(|path| path.to_string_lossy().ends_with(".graphql.json"))
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[gpui::test]
fn test_an_http_request_read_at_workspace_open_saves_to_its_file(cx: &mut TestAppContext) {
    let fixture = fixture(
        ItemId::new(),
        ItemId::new(),
        Some(http_request(ItemId::new())),
    );
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    let editor = active_tab::<RequestEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_keystrokes("end");
    cx.simulate_input("/open");
    save(cx);

    assert!(!picker_open(&workspace, cx), "it has a file: no picker");
    assert!(
        read(&fixture.root, &fixture.request_file).contains("/orders/open"),
        "the edit landed in the file it was read from"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the tab is clean"
    );
}

#[gpui::test]
fn test_two_folders_with_the_same_ids_each_save_into_their_own_root(cx: &mut TestAppContext) {
    // Two clones of one repository: the same workspace, collection and request ids.
    let (workspace_id, collection_id, request_id) = (ItemId::new(), ItemId::new(), ItemId::new());
    let first = fixture(workspace_id, collection_id, Some(http_request(request_id)));
    let second = fixture(workspace_id, collection_id, Some(http_request(request_id)));
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &first.root);
    // The window switches to the second clone, then opens its request.
    open_folder(cx, &workspace, &second.root);
    open_request(cx);
    active_tab::<RequestEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_keystrokes("end");
    cx.simulate_input("/second");
    save(cx);

    assert!(
        read(&second.root, &second.request_file).contains("/orders/second"),
        "the save lands in the folder the window has open"
    );
    assert!(
        !read(&first.root, &first.request_file).contains("/second"),
        "the other clone's file is untouched"
    );
}

#[gpui::test]
fn test_a_graphql_request_deleted_on_disk_is_not_written_back(cx: &mut TestAppContext) {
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
    cx.run_until_parked();

    // A teammate's pull deletes it; the watcher re-reads the folder.
    std::fs::remove_file(fixture.root.join(&fixture.request_file)).expect("the file is deleted");
    reread(cx, &workspace, &fixture.root);
    save(cx);

    assert!(
        !fixture.root.join(&fixture.request_file).exists(),
        "the save does not resurrect the deleted file"
    );
    assert!(
        graphql_files(&fixture.collection_dir).is_empty(),
        "nor writes it anywhere else"
    );
    assert!(
        !picker_open(&workspace, cx),
        "a lost file is not a new request"
    );
    assert!(
        cx.read(|cx| editor.read(cx).file_gone()),
        "the tab knows its file is gone"
    );
    let selector: &'static str = toast_message_selector(&gone_message(REQUEST_NAME)).leak();
    assert!(
        cx.debug_bounds(selector).is_some(),
        "the refused save says the file is no longer on disk"
    );
    assert!(
        cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the draft is kept"
    );
}

#[gpui::test]
fn test_a_failed_create_leaves_the_tab_untitled_and_save_asks_again(cx: &mut TestAppContext) {
    let fixture = fixture(ItemId::new(), ItemId::new(), None);
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("a GraphQL tab opens");
    cx.simulate_input(GRAPHQL_URL);
    save(cx);
    assert!(picker_open(&workspace, cx), "the picker asks where");

    // The collection goes away while the picker is open: the create cannot land.
    std::fs::remove_dir_all(&fixture.collection_dir).expect("the collection is deleted");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);

    let id = cx.read(|cx| editor.read(cx).draft().id);
    assert!(
        cx.read(|cx| file_for(&id, cx)).is_none(),
        "the tab has no file"
    );
    assert!(
        cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the draft stays unsaved"
    );
    assert!(
        cx.read(|cx| editor.read(cx).location().is_none()),
        "the tab still says Unsaved request"
    );
    save(cx);
    assert!(
        picker_open(&workspace, cx),
        "the next Save asks where again instead of saying a write is in flight"
    );
}

#[gpui::test]
fn test_save_while_the_picked_write_is_queued_makes_no_second_picker_or_file(
    cx: &mut TestAppContext,
) {
    let fixture = fixture(ItemId::new(), ItemId::new(), None);
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("a GraphQL tab opens");
    cx.simulate_input(GRAPHQL_URL);
    save(cx);
    assert!(picker_open(&workspace, cx), "the picker asks where");

    // Enter queues the write; Save again before it lands.
    press(cx, "enter");
    let keys = save_keys(cx);
    press(cx, keys);
    assert!(
        !picker_open(&workspace, cx),
        "a Save while the write is queued opens no second picker"
    );
    cx.run_until_parked();
    draw_window(cx);

    assert!(!picker_open(&workspace, cx));
    assert_eq!(
        graphql_files(&fixture.collection_dir).len(),
        1,
        "exactly one file is written"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the tab is clean"
    );
}
