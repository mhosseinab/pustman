//! A GraphQL History row recorded in the open folder, whose saved request has since been
//! saved at another URL (a security review finding): the folder no longer holds the request
//! as recorded, so the reopened GraphQL tab binds to the folder — its environment — but
//! never resolves the keychain. The GraphQL twin of `wire_history_tab_installation`'s
//! `wire_history_entry_of_a_request_saved_at_another_url_since_never_resolves_the_keychain`,
//! on the fixture and boot of `wire_history_graphql_binding`. Every value is obviously
//! fake.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{
    Auth, Collection, Environment, GraphQlRequest, ItemId, Request, Variable, VariableKind,
};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient, RequestBody, ResolvedRequest};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::environment::SelectEnvironment;
use pustman_actions::history::Focus as FocusHistory;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::send::set_http_client;
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::LocalStore;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const FOLDER_A_SECRET: &str = "token-REDACTED-example-s59r-a";
const A_BASE: &str = "https://graphql-a.example.test";
const REQUEST_NAME: &str = "Viewer query";
const QUERY: &str = "query Viewer($key: String) { viewer(key: $key) { id } }";
const VARIABLES: &str = r#"{"key": "{{token}}"}"#;

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    workspace_id: ItemId,
    environment_id: ItemId,
}

impl Fixture {
    fn workspace_key(&self) -> String {
        let canonical = std::fs::canonicalize(&self.root).expect("the fixture folder exists");
        pustman::scope_wiring::workspace_key(&self.workspace_id.to_string(), &canonical)
    }

    fn seed_secret(&self, keychain: &MemorySecretStore, secret: &str) {
        let key = SecretKey::new(
            self.workspace_key(),
            self.environment_id.to_string(),
            "token",
        )
        .expect("the fixture ids are valid keychain ids");
        keychain
            .set(&key, &SecretValue::new(secret))
            .expect("the fixture secret stores");
    }
}

fn variable(key: &str, value: Option<&str>, kind: VariableKind) -> Variable {
    Variable {
        key: key.to_string(),
        value: value.map(str::to_string),
        kind,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn save(root: &Path, item: Item) -> PathBuf {
    workspace_store::save_item(root, &item).expect("the fixture item is written")
}

/// A workspace with a "Dev" environment (`base_url` = `base`, and the secret `token`,
/// whose only value is the keychain's) and one collection holding one GraphQL request to
/// `{{base_url}}/graphql` whose variables send `{{token}}`.
fn fixture(base: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let workspace_id = ItemId::new();
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "GraphQL history workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let environment = Environment {
        id: ItemId::new(),
        name: "Dev".to_string(),
        variables: vec![
            variable("base_url", Some(base), VariableKind::Default),
            variable("token", None, VariableKind::Secret),
        ],
        extra: BTreeMap::new(),
    };
    let environment_id = environment.id;
    save(
        &root,
        Item {
            body: ItemBody::Environment(environment),
            dir: PathBuf::from("environments"),
            path: None,
        },
    );
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: REQUEST_NAME.to_string(),
        url: "{{base_url}}/graphql".to_string(),
        headers: Vec::new(),
        auth: Auth::None,
        query: QUERY.to_string(),
        variables: VARIABLES.to_string(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let collection = Collection {
        id: ItemId::new(),
        name: "Graph".to_string(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: vec![request.id],
        children: Vec::new(),
        extra: BTreeMap::new(),
    };
    let collection_file = save(
        &root,
        Item {
            body: ItemBody::Collection(collection),
            dir: PathBuf::from("collections"),
            path: None,
        },
    );
    let collection_dir = collection_file
        .parent()
        .expect("a collection file lives in its own directory")
        .to_path_buf();
    save(
        &root,
        Item {
            body: ItemBody::Request(Request::GraphQl(request)),
            dir: collection_dir,
            path: None,
        },
    );
    Fixture {
        _directory: directory,
        root,
        workspace_id,
        environment_id,
    }
}

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

/// Boot the app the way the binary does, over `store`, with a `FakeTransport` client
/// and `keychain` in place of the OS one.
fn boot<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
    keychain: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, FakeTransport, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(store))));
    let transport = FakeTransport::new(cx.executor());
    for _ in 0..6 {
        transport.push_response(Duration::ZERO, 200, br#"{"data":{}}"#.to_vec());
    }
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(|cx| set_http_client(client, cx));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    cx.update(|_window, cx| secret_values::install_inputs(cx, SecretInputs { store: keychain }));
    (workspace, transport, cx)
}

fn open_folder(cx: &mut VisualTestContext, workspace: &Entity<Workspace>, fixture: &Fixture) {
    let opener = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = fixture.root.clone();
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.open_folder(root, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn select_dev(cx: &mut VisualTestContext) {
    cx.dispatch_action(SelectEnvironment);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input("Dev");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
}

fn active_graphql_editor(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<GraphQlEditor>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .and_then(|item| item.to_any_view().downcast::<GraphQlEditor>().ok())
    })
}

/// Open the open folder's GraphQL request through quick open, as a user does.
fn open_saved_request(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
) -> Entity<GraphQlEditor> {
    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(REQUEST_NAME);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    active_graphql_editor(workspace, cx).expect("the saved request opens as a GraphQL tab")
}

/// Reopen the newest History row the way a user does and return the tab it opens,
/// which must be a GraphQL tab.
fn reopen_newest_entry(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
) -> Entity<GraphQlEditor> {
    let before = cx.read(|cx| workspace.read(cx).center_pane().read(cx).item_ids().len());
    cx.dispatch_action(FocusHistory);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    draw_window(cx);
    cx.run_until_parked();
    draw_window(cx);
    let after = cx.read(|cx| workspace.read(cx).center_pane().read(cx).item_ids().len());
    assert_eq!(
        after,
        before + 1,
        "the History row opens in a tab of its own"
    );
    active_graphql_editor(workspace, cx)
        .expect("a GraphQL History row reopens as a GraphQL tab, not an HTTP one")
}

fn send(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn body_text(request: &ResolvedRequest) -> String {
    match &request.body {
        RequestBody::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        _ => String::new(),
    }
}

fn carries(requests: &[ResolvedRequest], needle: &str) -> bool {
    requests.iter().any(|request| {
        request.url.as_str().contains(needle)
            || request
                .headers
                .iter()
                .any(|header| header.value.contains(needle))
            || body_text(request).contains(needle)
    })
}

fn installation_key(editor: &Entity<GraphQlEditor>, cx: &VisualTestContext) -> Option<String> {
    cx.read(|cx| editor.read(cx).installation_key().map(str::to_owned))
}

/// The fixture's GraphQL request is saved at `url`, and the open folder's watcher hands
/// the new snapshot over.
fn save_saved_request_at(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    fixture: &Fixture,
    url: &str,
) {
    let snapshot = workspace_store::open(&fixture.root).expect("the fixture folder opens");
    let mut item = snapshot
        .items
        .values()
        .find(|item| {
            matches!(&item.body, ItemBody::Request(Request::GraphQl(request))
                if request.name == REQUEST_NAME)
        })
        .cloned()
        .expect("the fixture holds its saved request");
    if let ItemBody::Request(Request::GraphQl(request)) = &mut item.body {
        request.url = url.to_string();
    }
    save(&fixture.root, item);
    let snapshot = workspace_store::open(&fixture.root).expect("the fixture folder opens");
    let opener = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.set_snapshot(snapshot, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn wire_graphql_history_row_of_a_request_saved_at_another_url_since_never_resolves_the_keychain(
    cx: &mut TestAppContext,
) {
    let folder = fixture(A_BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, FOLDER_A_SECRET);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain);
    open_folder(cx, &workspace, &folder);
    select_dev(cx);
    let saved = open_saved_request(cx, &workspace);
    send(&saved, cx);
    assert!(carries(&transport.requests(), FOLDER_A_SECRET));
    save_saved_request_at(cx, &workspace, &folder, "{{base_url}}/moved/graphql");
    let sent_before = transport.requests().len();

    let reopened = reopen_newest_entry(cx, &workspace);
    assert_eq!(
        cx.read(|cx| reopened.read(cx).draft().url.clone()),
        "{{base_url}}/graphql",
        "the reopened row is the one recorded before the move"
    );
    assert_eq!(
        installation_key(&reopened, cx),
        Some(folder.workspace_key()),
        "recorded in this folder: the tab binds to it"
    );
    send(&reopened, cx);
    let warned: Vec<String> = cx.read(|cx| {
        reopened
            .read(cx)
            .unresolved_warning()
            .map(|warning| warning.names().to_vec())
            .unwrap_or_default()
    });
    assert!(
        warned.iter().any(|name| name == "token") && !warned.iter().any(|name| name == "base_url"),
        "the environment resolves but the keychain secret does not, got {warned:?}"
    );
    let after = transport.requests();
    assert!(
        !carries(
            after.get(sent_before..).unwrap_or_default(),
            FOLDER_A_SECRET
        ),
        "the keychain secret is never sent"
    );
}
