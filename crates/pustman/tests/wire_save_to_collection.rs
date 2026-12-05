//! Every request kind saves into a collection (PRD §135): the Collections tree
//! creates a GraphQL request as a `.graphql.json` file that opens in the GraphQL editor,
//! and an untitled tab — GraphQL or HTTP — saved while a workspace is open asks where
//! ("Save <name> to…"), writes the file there through the tree's write queue, and is
//! then that file's tab: clean, bound to the file, and saving there without asking
//! again. With no workspace open, Save says to open one.
//!
//! Every test boots through the real `pustman::init_with_store` over an in-memory store
//! and opens temp folders through `WorkspaceOpen`, driving the app with its real keymap.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Auth, Collection, ItemId, Request};
use collections_panel::CollectionsTree;
use collections_panel::crud::NewGraphQlRequest as TreeNewGraphQlRequest;
use collections_panel::save_to_collection::SaveToCollectionModal;
use gpui::{Entity, Focusable, OperatingSystem, TestAppContext, VisualTestContext};
use pustman::StoreLocation;
use pustman_actions::workspace::{NewGraphQlRequest, NewRequest};
use request_editor::RequestEditor;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::save::{file_for, no_workspace_message};
use storage::LocalStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use workspace::{Item as _, Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const COLLECTION_NAME: &str = "Graph";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    collection_id: ItemId,
    /// The collection's own directory: where its children's files land.
    collection_dir: PathBuf,
}

/// A workspace holding one empty collection.
fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Save workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let collection = Collection {
        id: ItemId::new(),
        name: COLLECTION_NAME.to_string(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: Vec::new(),
        children: Vec::new(),
        extra: BTreeMap::new(),
    };
    let collection_id = collection.id;
    let collection_file = workspace_store::save_item(
        &root,
        &Item {
            body: ItemBody::Collection(collection),
            dir: PathBuf::from("collections"),
            path: None,
        },
    )
    .expect("the collection is written");
    let collection_dir = root.join(
        collection_file
            .parent()
            .expect("a collection file lives in its own directory"),
    );
    Fixture {
        _directory: directory,
        root,
        collection_id,
        collection_dir,
    }
}

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn boot(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let store = shared_store();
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

/// The request files directly in `dir` whose names end in `suffix`.
fn files_ending(dir: &Path, suffix: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("the collection directory reads")
        .map(|entry| entry.expect("the entry reads").path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(suffix))
        })
        .collect();
    files.sort();
    files
}

/// The collection's `order` as the disk holds it now.
fn collection_order(fixture: &Fixture) -> Vec<ItemId> {
    let snapshot = workspace_store::open(&fixture.root).expect("the workspace reads");
    match snapshot
        .items
        .get(&fixture.collection_id)
        .map(|item| &item.body)
    {
        Some(ItemBody::Collection(collection)) => collection.order.clone(),
        _ => panic!("the collection is in the workspace"),
    }
}

fn save_modal_open(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> bool {
    cx.read(|cx| {
        workspace
            .read(cx)
            .modal_layer()
            .active_modal::<SaveToCollectionModal>()
            .is_some()
    })
}

/// Ctrl/Cmd-S on the focused tab, then Enter on the picker's first target.
fn save_into_first_target(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    let keys = save_keys(cx);
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        save_modal_open(workspace, cx),
        "Save on a tab with no file asks where to save it"
    );
    let names = cx.read(|cx| {
        workspace
            .read(cx)
            .modal_layer()
            .active_modal::<SaveToCollectionModal>()
            .map(|modal| modal.read(cx).target_names())
            .unwrap_or_default()
    });
    assert_eq!(
        names,
        vec![COLLECTION_NAME],
        "the picker lists the workspace's collections"
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        !save_modal_open(workspace, cx),
        "Enter saves and closes the picker"
    );
}

#[gpui::test]
fn test_the_tree_creates_a_graphql_request_that_opens_in_the_graphql_editor(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    let tree = tree(&workspace, cx);
    let focus = cx.read(|cx| tree.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
    // The collection row, then the tree's New GraphQL Request under it.
    cx.simulate_keystrokes("down");
    cx.dispatch_action(TreeNewGraphQlRequest);
    cx.run_until_parked();
    draw_window(cx);

    let created = files_ending(&fixture.collection_dir, ".graphql.json");
    assert_eq!(
        created.len(),
        1,
        "the create writes one `.graphql.json` file into the collection"
    );
    let snapshot = workspace_store::open(&fixture.root).expect("the workspace reads");
    let request_id = snapshot
        .items
        .values()
        .find_map(|item| match &item.body {
            ItemBody::Request(Request::GraphQl(request)) => Some(request.id),
            _ => None,
        })
        .expect("the workspace holds the new GraphQL request");
    assert_eq!(
        collection_order(&fixture),
        vec![request_id],
        "the collection orders its new child"
    );

    // Its row sits right under the collection, which the create opened.
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx)
        .expect("opening the row gives a GraphQL editor tab");
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().id),
        request_id,
        "the tab is the created request"
    );

    // A tab opened from the tree saves to the file it was read from — no picker.
    cx.simulate_input("https://graphql.example.test/tree");
    cx.run_until_parked();
    let keys = save_keys(cx);
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    assert!(
        !save_modal_open(&workspace, cx),
        "a request read from the workspace already has its file"
    );
    assert_eq!(
        files_ending(&fixture.collection_dir, ".graphql.json"),
        created,
        "the save rewrites the same file"
    );
    let text = std::fs::read_to_string(&created[0]).expect("the file reads");
    assert!(
        text.contains("https://graphql.example.test/tree"),
        "the edit landed in the tree's file"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the tab is clean"
    );
}

#[gpui::test]
fn test_saving_an_untitled_graphql_tab_writes_it_into_the_picked_collection(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    draw_window(cx);
    let editor =
        active_tab::<GraphQlEditor>(&workspace, cx).expect("New GraphQL Request opens a tab");
    cx.simulate_input("https://graphql.example.test/v1");
    cx.run_until_parked();
    assert!(
        cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the typed URL is an unsaved edit"
    );

    save_into_first_target(&workspace, cx);

    let id = cx.read(|cx| editor.read(cx).draft().id);
    let written = files_ending(&fixture.collection_dir, ".graphql.json");
    assert_eq!(
        written.len(),
        1,
        "the request lands as one `.graphql.json` file"
    );
    let text = std::fs::read_to_string(&written[0]).expect("the written file reads");
    assert!(
        text.contains("https://graphql.example.test/v1"),
        "the file holds the tab's draft"
    );
    assert_eq!(
        collection_order(&fixture),
        vec![id],
        "the collection orders the saved request"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the saved tab is clean"
    );
    let bound = cx
        .read(|cx| file_for(&id, cx))
        .expect("the tab is bound to the file it was saved to");
    assert_eq!(
        bound
            .root
            .join(bound.item.path.expect("the placement has a path")),
        written[0],
        "the recorded placement is the written file"
    );

    // A second save writes the same file, without asking again.
    cx.simulate_input("/v2");
    cx.run_until_parked();
    let keys = save_keys(cx);
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    assert!(
        !save_modal_open(&workspace, cx),
        "a tab with a file saves without the picker"
    );
    assert_eq!(
        files_ending(&fixture.collection_dir, ".graphql.json"),
        written,
        "no second file appears"
    );
    let text = std::fs::read_to_string(&written[0]).expect("the written file reads");
    assert!(
        text.contains("/v1/v2"),
        "the second save landed in the file"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the tab is clean again"
    );
}

#[gpui::test]
fn test_saving_an_untitled_http_tab_writes_it_into_the_picked_collection(cx: &mut TestAppContext) {
    let fixture = fixture();
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    cx.dispatch_action(NewRequest);
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_tab::<RequestEditor>(&workspace, cx).expect("New Request opens a tab");
    cx.simulate_input("https://api.example.test/pets");
    cx.run_until_parked();
    assert!(
        cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the typed URL is an unsaved edit"
    );

    save_into_first_target(&workspace, cx);

    let id = cx.read(|cx| editor.read(cx).draft().id);
    let written = files_ending(&fixture.collection_dir, ".request.json");
    assert_eq!(written.len(), 1, "the request lands as one file");
    let text = std::fs::read_to_string(&written[0]).expect("the written file reads");
    assert!(
        text.contains("https://api.example.test/pets"),
        "the file holds the tab's draft"
    );
    assert_eq!(collection_order(&fixture), vec![id]);
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the saved tab is clean"
    );
    assert!(
        cx.read(|cx| file_for(&id, cx)).is_some(),
        "the tab is bound to the file it was saved to"
    );
}

#[gpui::test]
fn test_save_with_no_workspace_open_says_to_open_one(cx: &mut TestAppContext) {
    let (workspace, cx) = boot(cx);
    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    draw_window(cx);
    let editor =
        active_tab::<GraphQlEditor>(&workspace, cx).expect("New GraphQL Request opens a tab");
    cx.simulate_input("https://graphql.example.test");
    let keys = save_keys(cx);
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    draw_window(cx);

    let name = cx.read(|cx| editor.read(cx).draft().name.clone());
    let selector: &'static str = toast_message_selector(&no_workspace_message(&name)).leak();
    assert!(
        cx.debug_bounds(selector).is_some(),
        "the toast says to open or create a workspace"
    );
    assert!(!save_modal_open(&workspace, cx), "there is nowhere to pick");
    assert!(
        cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "nothing was written"
    );
}
