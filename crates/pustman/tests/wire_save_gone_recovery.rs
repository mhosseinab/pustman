//! A tab flagged "no longer on disk" is not refused forever: when the file comes
//! back (`git checkout`) the next Save writes it and clears the flag; when the window
//! moves to another folder, Save asks where in that folder. A file that is there but
//! cannot be read is neither written over nor called gone.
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
use gpui::{Entity, Focusable, OperatingSystem, TestAppContext, VisualTestContext};
use pustman::StoreLocation;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use request_editor::RequestEditor;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::save::unreadable_message;
use storage::LocalStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const REQUEST_NAME: &str = "Fetch orders";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    /// The request's file, relative to `root` (empty for a workspace without one).
    request_file: PathBuf,
}

fn http_request() -> Request {
    Request::Http(HttpRequest {
        id: ItemId::new(),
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

fn graphql_request() -> Request {
    Request::GraphQl(GraphQlRequest {
        id: ItemId::new(),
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

/// A workspace with one collection holding `request` (or nothing).
fn fixture(request: Option<Request>) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Recovery workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let collection = Collection {
        id: ItemId::new(),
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
                dir: collection_dir,
                path: None,
            },
        )
        .expect("the request is written"),
        None => PathBuf::new(),
    };
    Fixture {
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

fn focus_tab<V: Focusable>(editor: &Entity<V>, cx: &mut VisualTestContext) {
    let focus = cx.read(|cx| editor.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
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

#[gpui::test]
fn test_a_graphql_tab_flagged_gone_saves_again_once_its_file_is_restored(cx: &mut TestAppContext) {
    let fixture = fixture(Some(graphql_request()));
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_input("/restored");
    cx.run_until_parked();

    let file = fixture.root.join(&fixture.request_file);
    let bytes = std::fs::read(&file).expect("the file reads");
    std::fs::remove_file(&file).expect("the file is deleted");
    save(cx);
    assert!(
        cx.read(|cx| editor.read(cx).file_gone()),
        "the tab is flagged"
    );

    // `git checkout` brings the file back.
    std::fs::write(&file, bytes).expect("the file is restored");
    save(cx);

    let text = std::fs::read_to_string(&file).expect("the restored file reads");
    assert!(
        text.contains("/orders/restored"),
        "the save wrote the restored file"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).file_gone()),
        "the flag is cleared"
    );
}

#[gpui::test]
fn test_an_http_tab_flagged_gone_in_one_folder_gets_the_picker_in_another(cx: &mut TestAppContext) {
    let first = fixture(Some(http_request()));
    let second = fixture(None);
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &first.root);
    open_request(cx);
    let editor = active_tab::<RequestEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_keystrokes("end");
    cx.simulate_input("/elsewhere");
    cx.run_until_parked();
    std::fs::remove_file(first.root.join(&first.request_file)).expect("the file is deleted");
    save(cx);
    assert!(
        cx.read(|cx| editor.read(cx).file_gone().is_some()),
        "the tab is flagged gone in the first folder"
    );

    open_folder(cx, &workspace, &second.root);
    focus_tab(&editor, cx);
    save(cx);

    assert!(
        picker_open(&workspace, cx),
        "in the second folder it never had a file: Save asks where"
    );
}

#[gpui::test]
fn test_a_save_onto_an_unreadable_file_writes_nothing_and_does_not_call_it_gone(
    cx: &mut TestAppContext,
) {
    let fixture = fixture(Some(graphql_request()));
    let (workspace, cx) = boot(cx);
    open_folder(cx, &workspace, &fixture.root);
    open_request(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx).expect("the request opens");
    cx.simulate_input("/conflicted");
    cx.run_until_parked();

    // A conflicted merge leaves markers in the file.
    let file = fixture.root.join(&fixture.request_file);
    let conflicted = "<<<<<<< ours\n{\n=======\n}\n>>>>>>> theirs\n";
    std::fs::write(&file, conflicted).expect("the conflict is written");
    save(cx);

    assert_eq!(
        std::fs::read_to_string(&file).expect("the file reads"),
        conflicted,
        "nothing is written over the conflict"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).file_gone()),
        "an unreadable file is not gone"
    );
    let selector: &'static str = toast_message_selector(&unreadable_message(&file)).leak();
    assert!(
        cx.debug_bounds(selector).is_some(),
        "the save says it could not read it"
    );
}
