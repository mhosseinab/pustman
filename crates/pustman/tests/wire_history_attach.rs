//! History tabs bind to the open workspace (history-attach, human report: "when request
//! is detached when in history it should automatically be attached to current
//! workspace; comes from a different workspace should be asked if want to proceed").
//!
//! A row recorded in the open folder opens bound — no notice, its variables and keychain
//! secret resolve. A row with no recorded folder opens bound to the open folder the same
//! way, with no prompt. A row recorded in another folder opens with the connect confirm:
//! Connect binds it to the open folder, Cancel leaves it unbound with its History notice
//! and that notice's Connect. Booted and driven like
//! `wire_history_graphql_binding`; every value is obviously fake.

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
use request_editor::RequestEditor;
use request_editor::connect_confirm::CONNECT_CONFIRM_SELECTOR;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::send::set_http_client;
use request_editor::workspace_connect::WORKSPACE_CONNECT_NOTICE_SELECTOR;
use request_editor::workspace_connect::{KeptUnbound, WorkspaceConnect};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::{HistoryEntry, LocalStore};
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const FOLDER_A_SECRET: &str = "token-REDACTED-example-s59r-a";
const FOLDER_B_SECRET: &str = "token-REDACTED-example-s59r-b";
const A_BASE: &str = "https://graphql-a.example.test";
const B_BASE: &str = "https://graphql-b.example.test";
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

fn notice_shows(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(WORKSPACE_CONNECT_NOTICE_SELECTOR).is_some()
}

fn confirm_shows(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_some()
}

/// Send the folder-A request, then open folder B: the newest History row was recorded
/// in another folder.
fn record_in_a_then_open_b(
    cx: &mut TestAppContext,
) -> (
    Fixture,
    Fixture,
    Entity<Workspace>,
    FakeTransport,
    &mut VisualTestContext,
) {
    let folder_a = fixture(A_BASE);
    let folder_b = fixture(B_BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder_a.seed_secret(&keychain, FOLDER_A_SECRET);
    folder_b.seed_secret(&keychain, FOLDER_B_SECRET);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain);
    open_folder(cx, &workspace, &folder_a);
    select_dev(cx);
    let saved = open_saved_request(cx, &workspace);
    send(&saved, cx);
    open_folder(cx, &workspace, &folder_b);
    select_dev(cx);
    (folder_a, folder_b, workspace, transport, cx)
}

#[gpui::test]
fn test_history_row_from_this_folder_opens_bound_with_no_notice(cx: &mut TestAppContext) {
    let folder = fixture(A_BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, FOLDER_A_SECRET);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain);
    open_folder(cx, &workspace, &folder);
    select_dev(cx);
    let saved = open_saved_request(cx, &workspace);
    send(&saved, cx);
    let sent_before = transport.requests().len();

    let reopened = reopen_newest_entry(cx, &workspace);
    assert!(!confirm_shows(cx), "nothing to ask: it was recorded here");
    assert_eq!(
        cx.read(|cx| reopened.read(cx).workspace_connect().clone()),
        WorkspaceConnect::None
    );
    assert!(!notice_shows(cx), "no detached notice");
    assert_eq!(
        installation_key(&reopened, cx),
        Some(folder.workspace_key())
    );
    send(&reopened, cx);
    let after = transport.requests();
    let after = after.get(sent_before..).unwrap_or_default();
    assert!(carries(after, A_BASE), "its variables resolve");
    assert!(carries(after, FOLDER_A_SECRET), "its secret resolves");
}

#[gpui::test]
fn test_history_row_from_another_folder_asks_and_connect_binds_it(cx: &mut TestAppContext) {
    let (_folder_a, folder_b, workspace, transport, cx) = record_in_a_then_open_b(cx);
    let sent_before = transport.requests().len();

    let reopened = reopen_newest_entry(cx, &workspace);
    assert!(confirm_shows(cx), "History asks before it connects the tab");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);

    assert!(!confirm_shows(cx));
    assert_eq!(
        cx.read(|cx| reopened.read(cx).workspace_connect().clone()),
        WorkspaceConnect::None
    );
    assert!(!notice_shows(cx));
    assert_eq!(
        installation_key(&reopened, cx),
        Some(folder_b.workspace_key())
    );
    send(&reopened, cx);
    let after = transport.requests();
    let after = after.get(sent_before..).unwrap_or_default();
    assert!(
        carries(after, B_BASE),
        "the open folder's variables resolve"
    );
    assert!(
        carries(after, FOLDER_B_SECRET),
        "and, consented, its secret"
    );
    assert!(!carries(after, FOLDER_A_SECRET));
}

#[gpui::test]
fn test_history_row_from_another_folder_cancel_keeps_the_notice_and_its_connect(
    cx: &mut TestAppContext,
) {
    let (_folder_a, _folder_b, workspace, transport, cx) = record_in_a_then_open_b(cx);
    let sent_before = transport.requests().len();

    let reopened = reopen_newest_entry(cx, &workspace);
    assert!(confirm_shows(cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    draw_window(cx);

    assert!(!confirm_shows(cx));
    let state = cx.read(|cx| reopened.read(cx).workspace_connect().clone());
    assert!(
        state.is_offer(),
        "Connect stays for a change of mind: {state:?}"
    );
    assert_eq!(
        state.notice(),
        Some(KeptUnbound::History.reason("GraphQL history workspace"))
    );
    assert!(notice_shows(cx), "the History notice shows");
    assert_eq!(installation_key(&reopened, cx), None);
    send(&reopened, cx);
    let after = transport.requests();
    let after = after.get(sent_before..).unwrap_or_default();
    assert!(!carries(after, FOLDER_A_SECRET) && !carries(after, FOLDER_B_SECRET));

    // The notice's Connect asks again, and Connect then binds.
    cx.update(|window, cx| reopened.update(cx, |editor, cx| editor.connect_workspace(window, cx)));
    cx.run_until_parked();
    draw_window(cx);
    assert!(confirm_shows(cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(installation_key(&reopened, cx).is_some());
}

#[gpui::test]
fn test_history_row_with_no_recorded_folder_binds_with_no_prompt(cx: &mut TestAppContext) {
    let folder = fixture(A_BASE);
    let store = shared_store();
    let sent = GraphQlRequest {
        id: ItemId::new(),
        name: "Old GraphQL entry".to_string(),
        url: format!("{A_BASE}/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: QUERY.to_string(),
        variables: VARIABLES.to_string(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let http = http_engine::graphql::to_http_request(&sent).expect("the variables are JSON");
    store
        .lock()
        .expect("the lock is free")
        .history()
        .insert(&HistoryEntry {
            id: None,
            workspace_id: pustman::WORKSPACE_ID.to_string(),
            created_at: time::OffsetDateTime::now_utc(),
            protocol: http_engine::graphql::PROTOCOL.to_string(),
            method: "POST".to_string(),
            target: http.url.clone(),
            status: None,
            duration_ms: None,
            request_json: serde_json::to_value(&http).expect("the request serializes"),
            response_summary_json: None,
            response_body_prefix: None,
        })
        .expect("the keyless row stores");
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, FOLDER_A_SECRET);
    let (workspace, transport, cx) = boot(cx, &store, keychain);
    open_folder(cx, &workspace, &folder);
    select_dev(cx);

    let reopened = reopen_newest_entry(cx, &workspace);
    assert!(
        !confirm_shows(cx),
        "a row with no recorded folder is not asked about"
    );
    assert_eq!(
        installation_key(&reopened, cx),
        Some(folder.workspace_key()),
        "it binds to the open folder"
    );
    assert!(!cx.read(|cx| reopened.read(cx).workspace_connect().is_offer()));
    assert!(!notice_shows(cx));
    send(&reopened, cx);
    assert!(
        carries(&transport.requests(), FOLDER_A_SECRET),
        "the open folder's keychain secret resolves"
    );
}

#[gpui::test]
fn test_http_history_row_with_no_recorded_folder_binds_with_no_prompt(cx: &mut TestAppContext) {
    let folder = fixture(A_BASE);
    let store = shared_store();
    let request = api_model::HttpRequest {
        id: ItemId::new(),
        name: "Old HTTP entry".to_string(),
        method: api_model::Method::Get,
        url: format!("{A_BASE}/rest"),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: api_model::Body::None,
        auth: Auth::None,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    };
    store
        .lock()
        .expect("the lock is free")
        .history()
        .insert(&HistoryEntry {
            id: None,
            workspace_id: pustman::WORKSPACE_ID.to_string(),
            created_at: time::OffsetDateTime::now_utc(),
            protocol: "http".to_string(),
            method: "GET".to_string(),
            target: request.url.clone(),
            status: None,
            duration_ms: None,
            request_json: serde_json::to_value(&request).expect("the request serializes"),
            response_summary_json: None,
            response_body_prefix: None,
        })
        .expect("the keyless row stores");
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, _transport, cx) = boot(cx, &store, keychain);
    open_folder(cx, &workspace, &folder);

    cx.dispatch_action(FocusHistory);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    let reopened = cx
        .read(|cx| {
            workspace
                .read(cx)
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<RequestEditor>().ok())
        })
        .expect("the HTTP row opens as an HTTP tab");
    let key = |cx: &VisualTestContext| {
        cx.read(|cx| reopened.read(cx).installation_key().map(str::to_owned))
    };
    assert!(
        !confirm_shows(cx),
        "a row with no recorded folder is not asked about"
    );
    assert_eq!(
        key(cx),
        Some(folder.workspace_key()),
        "it binds to the open folder"
    );
    assert!(!notice_shows(cx));
}
