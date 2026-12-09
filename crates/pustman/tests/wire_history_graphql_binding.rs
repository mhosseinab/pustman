//! A GraphQL History row reopens as a GraphQL tab under exactly the History binding an
//! HTTP row gets: recorded in the open folder, it gets that
//! folder's installation key and keychain; recorded in another folder, it stays unbound,
//! is never offered a Connect, and stays so after a relaunch; recorded with no folder at
//! all, it binds to the open folder with no prompt. The rules are `scope_wiring`'s one
//! `WiredEditor` rule — these tests mirror `wire_history_tab_installation` and
//! `wire_connect_unbound_tab` for the GraphQL kind.
//!
//! Every test boots through the real `pustman::init_with_store` over an in-memory store,
//! opens temp folders through `WorkspaceOpen`, keeps secrets in a `MemorySecretStore`,
//! sends through a `FakeTransport` (so the app's history recorder writes the rows) and
//! reopens rows the way a user does: `history::Focus`, Down, Enter. Every value is
//! obviously fake.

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
use request_editor::connect_confirm::CONNECT_CONFIRM_SELECTOR;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::send::set_http_client;
use request_editor::workspace_connect::{KeptUnbound, WorkspaceConnect};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::{HistoryEntry, LocalStore};
use ui::test_support::draw_window;
use workspace::{SAVE_DEBOUNCE, Workspace, WorkspaceOpen};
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

/// History asked to connect the tab as it opened; the user cancels, so it stays unbound
/// for its History reason with the notice's Connect left for a change of mind.
fn cancel_and_assert_offered_as_history(
    editor: &Entity<GraphQlEditor>,
    cx: &mut VisualTestContext,
) {
    assert!(
        cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_some(),
        "History asks before it connects the tab"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    draw_window(cx);
    let state = cx.read(|cx| editor.read(cx).workspace_connect().clone());
    assert!(
        state.is_offer(),
        "a cancelled History tab keeps its Connect: {state:?}"
    );
    assert_eq!(
        state.notice(),
        Some(KeptUnbound::History.reason("GraphQL history workspace")),
        "the notice says it was opened from History: {state:?}"
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).kept_unbound()),
        Some(KeptUnbound::History)
    );
    assert_eq!(installation_key(editor, cx), None, "it is bound to nothing");
}

/// The tab stays unbound for its History reason and is offered no Connect.
fn assert_kept_unbound_as_history(editor: &Entity<GraphQlEditor>, cx: &VisualTestContext) {
    let state = cx.read(|cx| editor.read(cx).workspace_connect().clone());
    assert!(
        !state.is_offer(),
        "a History tab is never offered a Connect: {state:?}"
    );
    assert!(
        matches!(
            state,
            WorkspaceConnect::Unavailable {
                kind: KeptUnbound::History,
                ..
            }
        ),
        "the notice says it was opened from History: {state:?}"
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).kept_unbound()),
        Some(KeptUnbound::History)
    );
    assert_eq!(installation_key(editor, cx), None, "it is bound to nothing");
}

#[gpui::test]
fn wire_graphql_history_row_recorded_in_this_folder_gets_its_key_and_keychain(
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
    let sent_before = transport.requests().len();

    let reopened = reopen_newest_entry(cx, &workspace);
    assert_eq!(
        cx.read(|cx| reopened.read(cx).draft().query.clone()),
        QUERY,
        "the query comes back"
    );
    assert_eq!(
        cx.read(|cx| reopened.read(cx).draft().variables.clone()),
        VARIABLES,
        "the variables come back as typed"
    );
    assert_eq!(
        cx.read(|cx| reopened
            .read(cx)
            .history_origin()
            .map(|origin| origin.installation_key.clone())),
        Some(folder.workspace_key()),
        "the tab carries the folder its row was recorded in"
    );
    assert_eq!(
        installation_key(&reopened, cx),
        Some(folder.workspace_key()),
        "recorded here: the tab gets this folder's installation key"
    );
    send(&reopened, cx);
    let after = transport.requests();
    let after = after.get(sent_before..).unwrap_or_default();
    assert!(
        carries(after, FOLDER_A_SECRET),
        "a row of a request this folder holds, recorded here, resolves its keychain secret"
    );
    assert!(
        after
            .iter()
            .any(|request| request.url.as_str().starts_with(A_BASE)),
        "and its environment"
    );
}

#[gpui::test]
fn wire_graphql_history_row_from_another_folder_stays_unbound_after_a_relaunch(
    cx: &mut TestAppContext,
) {
    let folder_a = fixture(A_BASE);
    let folder_b = fixture(B_BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder_a.seed_secret(&keychain, FOLDER_A_SECRET);
    folder_b.seed_secret(&keychain, FOLDER_B_SECRET);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, Arc::clone(&keychain));
    open_folder(cx, &workspace, &folder_a);
    select_dev(cx);
    let saved = open_saved_request(cx, &workspace);
    send(&saved, cx);
    assert!(carries(&transport.requests(), FOLDER_A_SECRET));

    open_folder(cx, &workspace, &folder_b);
    select_dev(cx);
    let sent_before = transport.requests().len();
    let reopened = reopen_newest_entry(cx, &workspace);
    cancel_and_assert_offered_as_history(&reopened, cx);
    send(&reopened, cx);
    let after = transport.requests();
    let after = after.get(sent_before..).unwrap_or_default();
    assert!(
        !carries(after, FOLDER_A_SECRET) && !carries(after, FOLDER_B_SECRET),
        "a row from another folder never sends a keychain secret"
    );
    assert!(
        !carries(after, B_BASE),
        "nor the open folder's environment host"
    );
    let reopened_id = cx.read(|cx| reopened.read(cx).draft().id);

    // Relaunch over the same store with folder B open: the tab comes back as a GraphQL
    // tab, still kept unbound for its History reason.
    cx.executor()
        .advance_clock(SAVE_DEBOUNCE + Duration::from_secs(3));
    cx.run_until_parked();
    cx.update(|_window, cx| {
        pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store)))
    });
    let (relaunched, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    cx.update(|_window, cx| {
        secret_values::install_inputs(
            cx,
            SecretInputs {
                store: keychain.clone(),
            },
        )
    });
    open_folder(cx, &relaunched, &folder_b);
    let restored = cx
        .read(|cx| {
            relaunched
                .read(cx)
                .center_pane()
                .read(cx)
                .items()
                .filter_map(|item| item.to_any_view().downcast::<GraphQlEditor>().ok())
                .find(|editor| editor.read(cx).draft().id == reopened_id)
        })
        .expect("the History GraphQL tab comes back as a GraphQL tab after the relaunch");
    assert_kept_unbound_as_history(&restored, cx);
}

#[gpui::test]
fn wire_keyless_graphql_history_row_binds_with_no_prompt(cx: &mut TestAppContext) {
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
    assert_eq!(
        cx.read(|cx| reopened.read(cx).history_origin().cloned()),
        None
    );
    assert!(
        cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_none(),
        "a keyless row is not asked about"
    );
    assert_eq!(
        installation_key(&reopened, cx),
        Some(folder.workspace_key()),
        "a keyless row binds to the open folder"
    );
    send(&reopened, cx);
    assert!(
        carries(&transport.requests(), FOLDER_A_SECRET),
        "a keyless row resolves the open folder's keychain"
    );
}
