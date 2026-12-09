//! A request reopened from History resolves the open workspace's Global variables and
//! Global secrets, whatever it was when it was sent: unsaved (Untitled), saved, or saved
//! at another URL since. Every History row was recorded locally by this app and its URL
//! shows before Send, so a row recorded in the open folder — or with no folder at all —
//! binds to it in full: globals, active environment, keychain and restore key. A row
//! recorded in another folder is still asked about first, and resolves nothing until the
//! user confirms (`pustman::scope_wiring`'s module docs).
//!
//! Every test boots through the real `pustman::init_with_store` over an in-memory store,
//! opens temp folders through `WorkspaceOpen`, keeps the keychain in a
//! `MemorySecretStore`, sends HTTP and GraphQL through a `FakeTransport` (so the app's
//! own recorder writes the rows) and reopens rows the way a user does: `history::Focus`,
//! Down, Enter. Session rows (WebSocket, Socket.IO, gRPC) are written with the key the
//! recorder stores and reopened the same way. Every value is obviously fake.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{
    Auth, Body, Collection, DescriptorSource, Environment, GrpcRequest, HttpRequest, ItemId,
    Method, Request, SocketIoRequest, Variable, VariableKind,
};
use console::ConsoleStore;
use environment_picker::env_editor::{EnvEditor, Open as OpenVariables, Save as SaveVariables};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{Action, AppContext, BorrowAppContext, Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient, RequestBody, ResolvedRequest};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::environment::SelectEnvironment;
use pustman_actions::history::Focus as FocusHistory;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use pustman_actions::workspace::{NewGraphQlRequest, NewRequest};
use request_editor::RequestEditor;
use request_editor::connect_confirm::CONNECT_CONFIRM_SELECTOR;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::grpc_editor::{self, GrpcEditor};
use request_editor::send::set_http_client;
use request_editor::session_history::{socketio_history_shape, websocket_history_shape};
use request_editor::socketio_editor::{self, SocketIoEditor};
use request_editor::variable_line::{EntryState, VariableLineEntry};
use request_editor::websocket_editor::{self, ConnectionState, WebSocketEditor};
use request_editor::workspace_connect::WORKSPACE_CONNECT_NOTICE_SELECTOR;
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::{HistoryEntry, LocalStore};
use ui::test_support::draw_window;
use websocket_client::test_echo_server::TestEchoServer;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

/// The Global secret, as in the user's report.
const SECRET: &str = "gh_api_key";
/// The Global variable beside it.
const BASE_VARIABLE: &str = "gh_base";

const SECRET_VALUE: &str = "token-REDACTED-example-global";
const OTHER_SECRET_VALUE: &str = "token-REDACTED-example-other";

const BASE: &str = "https://api.example.test";
const OTHER_BASE: &str = "https://other.example.test";
const EDITED_BASE: &str = "https://edited.example.test";
const OVERRIDE_BASE: &str = "https://override.example.test";

/// Where every request in these tests sends: the Global in the host, the Global secret
/// in the query (a credential header would be masked whole by History).
const TEMPLATE: &str = "{{gh_base}}/graphql?key={{gh_api_key}}";

const SAVED_REQUEST_NAME: &str = "Saved viewer";

/// How long a WebSocket connect may take.
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    workspace_id: ItemId,
}

impl Fixture {
    fn workspace_key(&self) -> String {
        let canonical = std::fs::canonicalize(&self.root).expect("the fixture folder exists");
        pustman::scope_wiring::workspace_key(&self.workspace_id.to_string(), &canonical)
    }

    fn secret_key(&self) -> SecretKey {
        SecretKey::new(self.workspace_key(), "globals", SECRET).expect("the key is representable")
    }

    fn seed_secret(&self, keychain: &MemorySecretStore, value: &str) {
        keychain
            .set(&self.secret_key(), &SecretValue::new(value))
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

/// A workspace whose globals are `gh_base` = `base` and the secret `gh_api_key` (its
/// only value is the keychain's), with an environment "Override" that redefines
/// `gh_base`, and one collection holding an HTTP request to [`TEMPLATE`].
fn fixture(base: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let workspace_id = ItemId::new();
    let globals = serde_json::to_value(vec![
        variable(BASE_VARIABLE, Some(base), VariableKind::Default),
        variable(SECRET, None, VariableKind::Secret),
    ])
    .expect("the globals serialize");
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "Global secrets workspace",
        "format_version": "1.0",
        "variables": globals,
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    save(
        &root,
        Item {
            body: ItemBody::Environment(Environment {
                id: ItemId::new(),
                name: "Override".to_string(),
                variables: vec![variable(
                    BASE_VARIABLE,
                    Some(OVERRIDE_BASE),
                    VariableKind::Default,
                )],
                extra: BTreeMap::new(),
            }),
            dir: PathBuf::from("environments"),
            path: None,
        },
    );
    let request = http_request(SAVED_REQUEST_NAME, TEMPLATE);
    let collection = Collection {
        id: ItemId::new(),
        name: "GitHub".to_string(),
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
            body: ItemBody::Request(Request::Http(request)),
            dir: collection_dir,
            path: None,
        },
    );
    Fixture {
        _directory: directory,
        root,
        workspace_id,
    }
}

fn http_request(name: &str, url: &str) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: name.to_string(),
        method: Method::Get,
        url: url.to_string(),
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

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

/// Boot the app the way the binary does, over `store`, with a `FakeTransport` client and
/// `keychain` in place of the OS one, then open `folder` when one is given.
fn boot<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
    keychain: Arc<MemorySecretStore>,
    folder: Option<&Fixture>,
) -> (Entity<Workspace>, FakeTransport, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(store))));
    let transport = FakeTransport::new(cx.executor());
    for _ in 0..8 {
        transport.push_response(Duration::ZERO, 200, br#"{"data":{}}"#.to_vec());
    }
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(|cx| set_http_client(client, cx));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    cx.update(|_window, cx| secret_values::install_inputs(cx, SecretInputs { store: keychain }));
    if let Some(folder) = folder {
        open_folder(cx, &workspace, folder);
    }
    draw_window(cx);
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

fn select_environment(cx: &mut VisualTestContext, name: &str) {
    cx.dispatch_action(SelectEnvironment);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(name);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
}

fn active_item<T: 'static>(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<T>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .and_then(|item| item.to_any_view().downcast::<T>().ok())
    })
}

fn tab_count(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> usize {
    cx.read(|cx| workspace.read(cx).center_pane().read(cx).item_ids().len())
}

/// An Untitled GraphQL tab, as New GraphQL Request opens it, with [`TEMPLATE`] typed in.
fn untitled_graphql(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Entity<GraphQlEditor> {
    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    cx.simulate_input(TEMPLATE);
    cx.run_until_parked();
    draw_window(cx);
    active_item::<GraphQlEditor>(workspace, cx).expect("a GraphQL tab opened")
}

/// An Untitled HTTP tab, as New Request opens it, with [`TEMPLATE`] typed in.
fn untitled_http(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Entity<RequestEditor> {
    cx.dispatch_action(NewRequest);
    cx.run_until_parked();
    cx.simulate_input(TEMPLATE);
    cx.run_until_parked();
    draw_window(cx);
    active_item::<RequestEditor>(workspace, cx).expect("an HTTP tab opened")
}

/// Open the collection's saved request through quick open, as a user does.
fn open_saved_request(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
) -> Entity<RequestEditor> {
    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(SAVED_REQUEST_NAME);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    active_item::<RequestEditor>(workspace, cx).expect("the saved request opens")
}

/// Reopen a History row the way a user does — focus History, Down, Enter — and return
/// the tab it opens, which must be a new tab of kind `T`, and the active one. The list
/// keeps its selection, so each call opens the row below the one the last call opened.
fn reopen_newest<T: 'static>(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
) -> Entity<T> {
    let before = tab_count(workspace, cx);
    cx.dispatch_action(FocusHistory);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    draw_window(cx);
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        tab_count(workspace, cx),
        before + 1,
        "the History row opens in a tab of its own"
    );
    active_item::<T>(workspace, cx).expect("the reopened row is the active tab, of its kind")
}

fn send_http(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn send_graphql(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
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

/// The requests sent since `before` of them were.
fn sent_since(transport: &FakeTransport, before: usize) -> Vec<ResolvedRequest> {
    transport
        .requests()
        .get(before..)
        .unwrap_or_default()
        .to_vec()
}

fn is_resolved(line: &[VariableLineEntry], name: &str) -> bool {
    line.iter()
        .any(|entry| entry.name == name && matches!(entry.state, EntryState::Resolved { .. }))
}

/// Both Globals resolve on `line`, the secret from the keychain, and nothing on it says
/// a value is missing.
fn assert_line_resolves_both(line: &[VariableLineEntry], what: &str) {
    assert!(
        is_resolved(line, BASE_VARIABLE),
        "{what}: the Global resolves, got {line:?}"
    );
    assert!(
        line.iter().any(|entry| entry.name == SECRET
            && matches!(entry.state, EntryState::Resolved { secret: true, .. })),
        "{what}: the Global secret resolves from the keychain, got {line:?}"
    );
    assert!(
        !line
            .iter()
            .any(|entry| matches!(entry.state, EntryState::Unresolved { .. })),
        "{what}: no unresolved or missing-value entry shows, got {line:?}"
    );
}

/// A reopened GraphQL tab bound in full: no prompt or notice, both Globals resolve, and
/// its send carries the Global secret to `base` with no warning or error.
fn assert_graphql_bound(
    reopened: &Entity<GraphQlEditor>,
    folder: &Fixture,
    transport: &FakeTransport,
    base: &str,
    secret: &str,
    cx: &mut VisualTestContext,
) {
    assert!(
        cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_none(),
        "the reopened row is not asked about"
    );
    assert!(
        cx.debug_bounds(WORKSPACE_CONNECT_NOTICE_SELECTOR).is_none(),
        "no unbound notice shows"
    );
    cx.read(|cx| {
        let editor = reopened.read(cx);
        assert_eq!(
            editor.installation_key(),
            Some(folder.workspace_key().as_str())
        );
        assert_eq!(
            editor.restore_binding(),
            Some(folder.workspace_key().as_str()),
            "the binding is kept for a restart"
        );
        assert_line_resolves_both(editor.variable_line(), "the reopened GraphQL tab");
    });
    let before = transport.requests().len();
    send_graphql(reopened, cx);
    cx.read(|cx| {
        let editor = reopened.read(cx);
        assert!(
            editor.unresolved_warning().is_none(),
            "the send is not held back"
        );
        assert!(editor.inline_error().is_none(), "the send does not fail");
    });
    let sent = sent_since(transport, before);
    assert!(carries(&sent, secret), "the send carries the Global secret");
    assert!(
        sent.iter()
            .all(|request| request.url.as_str().starts_with(base)),
        "the send goes to the resolved Global host"
    );
}

/// Insert a History row for `request` as the recorder stores one: protocol `protocol`,
/// recorded in the folder whose key is `installation_key`.
fn insert_row(
    store: &Arc<Mutex<LocalStore>>,
    protocol: &str,
    request: &HttpRequest,
    installation_key: Option<&str>,
) {
    insert_row_aged(store, protocol, request, installation_key, 0);
}

/// [`insert_row`] for a row sent `age_seconds` ago.
fn insert_row_aged(
    store: &Arc<Mutex<LocalStore>>,
    protocol: &str,
    request: &HttpRequest,
    installation_key: Option<&str>,
    age_seconds: i64,
) {
    store
        .lock()
        .expect("the lock is free")
        .history()
        .insert_recorded_in(
            &HistoryEntry {
                id: None,
                workspace_id: pustman::WORKSPACE_ID.to_string(),
                created_at: time::OffsetDateTime::now_utc() - time::Duration::seconds(age_seconds),
                protocol: protocol.to_string(),
                method: request.method.as_str().to_string(),
                target: request.url.clone(),
                status: None,
                duration_ms: Some(10),
                request_json: serde_json::to_value(request).expect("the request serializes"),
                response_summary_json: None,
                response_body_prefix: None,
            },
            installation_key,
        )
        .expect("the row stores");
}

/// What a WebSocket session row records for an unsaved request to `url`, its Bearer
/// token the Global secret.
fn websocket_row(url: &str) -> HttpRequest {
    let mut shape = http_request("Untitled", url);
    shape.auth = Auth::Bearer {
        token: Some(format!("{{{{{SECRET}}}}}")),
        extra: BTreeMap::new(),
    };
    websocket_history_shape(&shape, &[])
}

fn socketio_row() -> HttpRequest {
    let request = SocketIoRequest {
        id: ItemId::new(),
        name: "Untitled".to_string(),
        url: TEMPLATE.to_string(),
        path: "/socket.io".to_string(),
        namespace: "/".to_string(),
        headers: Vec::new(),
        auth_payload: String::new(),
        handshake_timeout_ms: None,
        listen: Vec::new(),
        all_events: true,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    };
    socketio_history_shape(&http_request("Untitled", TEMPLATE), &request)
}

/// A gRPC row of an unsaved call whose target is the Global and whose Bearer token is
/// the Global secret. Its descriptors come from (no) `.proto` files, so binding never
/// dials reflection.
fn grpc_row() -> HttpRequest {
    grpc_editor::grpc_history_shape(&GrpcRequest {
        id: ItemId::new(),
        name: "Untitled".to_string(),
        target: format!("{{{{{BASE_VARIABLE}}}}}"),
        service: "helloworld.Greeter".to_string(),
        method: "SayHello".to_string(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::Bearer {
            token: Some(format!("{{{{{SECRET}}}}}")),
            extra: BTreeMap::new(),
        },
        deadline_ms: None,
        tls: true,
        descriptor_source: DescriptorSource::ProtoFiles {
            files: Vec::new(),
            import_paths: Vec::new(),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    })
}

/// What a GraphQL send's row records for an unsaved request to [`TEMPLATE`].
fn graphql_row() -> HttpRequest {
    let sent = api_model::GraphQlRequest {
        id: ItemId::new(),
        name: "Untitled".to_string(),
        url: TEMPLATE.to_string(),
        headers: Vec::new(),
        auth: Auth::None,
        query: "{ viewer { id } }".to_string(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    http_engine::graphql::to_http_request(&sent).expect("the request converts")
}

/// The user's flow: an Untitled GraphQL request using the Global secret is sent, then
/// reopened from History and sent again.
#[gpui::test]
fn test_unsaved_graphql_request_reopened_from_history_resolves_the_global_secret(
    cx: &mut TestAppContext,
) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain, Some(&folder));

    let untitled = untitled_graphql(&workspace, cx);
    send_graphql(&untitled, cx);
    assert!(
        carries(&transport.requests(), SECRET_VALUE),
        "the Untitled tab itself resolves the Global secret"
    );

    let reopened = reopen_newest::<GraphQlEditor>(cx, &workspace);
    assert_graphql_bound(&reopened, &folder, &transport, BASE, SECRET_VALUE, cx);
}

#[gpui::test]
fn test_unsaved_http_request_reopened_from_history_resolves_the_global_secret(
    cx: &mut TestAppContext,
) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain, Some(&folder));

    let untitled = untitled_http(&workspace, cx);
    send_http(&untitled, cx);
    assert!(carries(&transport.requests(), SECRET_VALUE));

    let reopened = reopen_newest::<RequestEditor>(cx, &workspace);
    assert!(cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_none());
    cx.read(|cx| {
        let editor = reopened.read(cx);
        assert_eq!(
            editor.installation_key(),
            Some(folder.workspace_key().as_str())
        );
        assert_eq!(
            editor.restore_binding(),
            Some(folder.workspace_key().as_str())
        );
        assert_line_resolves_both(editor.variable_line(), "the reopened HTTP tab");
    });
    let before = transport.requests().len();
    send_http(&reopened, cx);
    assert!(cx.read(|cx| reopened.read(cx).unresolved_warning().is_none()));
    let sent = sent_since(&transport, before);
    assert!(carries(&sent, SECRET_VALUE), "the send carries the secret");
    assert!(
        sent.iter()
            .all(|request| request.url.as_str().starts_with(BASE))
    );
}

/// WebSocket, Socket.IO and gRPC rows of unsaved requests, recorded in the open folder,
/// reopen bound in full: the Globals and the keychain secret resolve, and the binding is
/// kept for a restart.
#[gpui::test]
fn test_unsaved_session_rows_reopened_from_history_resolve_the_global_secret(
    cx: &mut TestAppContext,
) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    let key = folder.workspace_key();
    // Newest first, the order the calls below reopen them: WebSocket, Socket.IO, gRPC.
    insert_row_aged(&store, grpc_editor::PROTOCOL, &grpc_row(), Some(&key), 3);
    insert_row_aged(
        &store,
        socketio_editor::PROTOCOL,
        &socketio_row(),
        Some(&key),
        2,
    );
    insert_row_aged(
        &store,
        websocket_editor::PROTOCOL,
        &websocket_row(TEMPLATE),
        Some(&key),
        1,
    );
    let (workspace, _transport, cx) = boot(cx, &store, keychain, Some(&folder));

    let websocket = reopen_newest::<WebSocketEditor>(cx, &workspace);
    assert!(cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_none());
    cx.read(|cx| {
        let editor = websocket.read(cx);
        assert_eq!(editor.binding().installation_key(), Some(key.as_str()));
        assert_eq!(editor.restore_binding(), Some(key.as_str()));
        assert_line_resolves_both(editor.variable_line(), "the reopened WebSocket tab");
        assert!(matches!(editor.state(), ConnectionState::Idle));
    });

    let socketio = reopen_newest::<SocketIoEditor>(cx, &workspace);
    assert!(cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_none());
    cx.read(|cx| {
        let editor = socketio.read(cx);
        assert_eq!(editor.binding().installation_key(), Some(key.as_str()));
        assert_eq!(editor.restore_binding(), Some(key.as_str()));
        assert_line_resolves_both(editor.variable_line(), "the reopened Socket.IO tab");
    });

    let grpc = reopen_newest::<GrpcEditor>(cx, &workspace);
    assert!(cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_none());
    cx.read(|cx| {
        let editor = grpc.read(cx);
        assert_eq!(editor.binding().installation_key(), Some(key.as_str()));
        assert_eq!(editor.restore_binding(), Some(key.as_str()));
        let call = editor
            .resolve_for_test()
            .unwrap_or_else(|error| panic!("the gRPC call resolves, got {error:?}"));
        assert_eq!(call.target, BASE, "the Global resolves in the target");
        assert!(
            matches!(&call.auth, Auth::Bearer { token: Some(token), .. } if token == SECRET_VALUE),
            "the call carries the Global secret"
        );
    });
}

/// The WebSocket row's reopened tab, connected, sends the Global secret in its upgrade.
#[gpui::test]
async fn test_unsaved_websocket_row_reopened_from_history_connects_with_the_global_secret(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let keychain = Arc::new(MemorySecretStore::new());
    let store = shared_store();
    let (workspace, _transport, cx) = boot(cx, &store, Arc::clone(&keychain), None);
    let handle = cx.read(gpui_tokio::Tokio::handle);
    let server = TestEchoServer::start(&handle).expect("the echo server binds a loopback port");
    let socket_base = server.url("/");
    let folder = fixture(socket_base.trim_end_matches('/'));
    folder.seed_secret(&keychain, SECRET_VALUE);
    let key = folder.workspace_key();
    insert_row(
        &store,
        websocket_editor::PROTOCOL,
        &websocket_row("{{gh_base}}/"),
        Some(&key),
    );
    // The History list re-reads the store whenever the console changes (a send does).
    cx.update(|_, cx| cx.update_global::<ConsoleStore, _>(|_, _| {}));
    cx.run_until_parked();
    open_folder(cx, &workspace, &folder);

    let websocket = reopen_newest::<WebSocketEditor>(cx, &workspace);
    cx.update(|window, cx| websocket.update(cx, |editor, cx| editor.connect(window, cx)));
    let mut waited = Duration::ZERO;
    loop {
        cx.run_until_parked();
        if cx.read(|cx| {
            matches!(
                websocket.read(cx).state(),
                ConnectionState::Connected { .. }
            )
        }) {
            break;
        }
        assert!(
            waited < WAIT,
            "the reopened WebSocket tab never connected: {:?}",
            cx.read(|cx| websocket.read(cx).inline_error().cloned())
        );
        cx.executor().timer(POLL).await;
        waited += POLL;
    }
    let upgrades = server.upgrades();
    let upgrade = upgrades.first().expect("the server saw the upgrade");
    assert!(
        upgrade.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("authorization") && value == &format!("Bearer {SECRET_VALUE}")
        }),
        "the Global secret resolves into the upgrade's Bearer token"
    );
}

/// A saved request whose URL changed after the row was recorded still gets the keychain
/// when the row is reopened.
#[gpui::test]
fn test_saved_request_moved_after_recording_gets_the_keychain_when_reopened(
    cx: &mut TestAppContext,
) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain, Some(&folder));
    let saved = open_saved_request(cx, &workspace);
    send_http(&saved, cx);
    assert!(carries(&transport.requests(), SECRET_VALUE));

    // The saved request moves to another URL on disk; the watcher hands it over.
    let snapshot = workspace_store::open(&folder.root).expect("the fixture folder opens");
    let mut item = snapshot
        .items
        .values()
        .find(|item| {
            matches!(&item.body, ItemBody::Request(Request::Http(request))
                if request.name == SAVED_REQUEST_NAME)
        })
        .cloned()
        .expect("the fixture holds its saved request");
    if let ItemBody::Request(Request::Http(request)) = &mut item.body {
        request.url = "{{gh_base}}/moved?key={{gh_api_key}}".to_string();
    }
    save(&folder.root, item);
    let snapshot = workspace_store::open(&folder.root).expect("the fixture folder opens");
    let opener = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.set_snapshot(snapshot, cx)));
    cx.run_until_parked();

    let reopened = reopen_newest::<RequestEditor>(cx, &workspace);
    assert!(cx.read(|cx| reopened.read(cx).draft().url.contains("/graphql")));
    cx.read(|cx| {
        assert_line_resolves_both(reopened.read(cx).variable_line(), "the moved request's row")
    });
    let before = transport.requests().len();
    send_http(&reopened, cx);
    assert!(cx.read(|cx| reopened.read(cx).unresolved_warning().is_none()));
    assert!(carries(&sent_since(&transport, before), SECRET_VALUE));
}

/// A row with no recorded folder binds in full to the open folder, with no prompt.
#[gpui::test]
fn test_row_with_no_recorded_folder_binds_in_full_with_no_prompt(cx: &mut TestAppContext) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    insert_row(&store, http_engine::graphql::PROTOCOL, &graphql_row(), None);
    let (workspace, transport, cx) = boot(cx, &store, keychain, Some(&folder));

    let reopened = reopen_newest::<GraphQlEditor>(cx, &workspace);
    assert_graphql_bound(&reopened, &folder, &transport, BASE, SECRET_VALUE, cx);
}

/// A row recorded in another folder is still offered a Connect: nothing resolves until
/// the user confirms, and then the open folder's values do.
#[gpui::test]
fn test_row_from_another_folder_is_offered_connect_and_resolves_nothing_before_confirm(
    cx: &mut TestAppContext,
) {
    let folder_a = fixture(BASE);
    let folder_b = fixture(OTHER_BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder_a.seed_secret(&keychain, SECRET_VALUE);
    folder_b.seed_secret(&keychain, OTHER_SECRET_VALUE);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain, Some(&folder_a));
    let untitled = untitled_graphql(&workspace, cx);
    send_graphql(&untitled, cx);
    open_folder(cx, &workspace, &folder_b);

    let reopened = reopen_newest::<GraphQlEditor>(cx, &workspace);
    assert!(
        cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_some(),
        "a row from another folder is asked about"
    );
    cx.read(|cx| {
        let editor = reopened.read(cx);
        assert_eq!(
            editor.installation_key(),
            None,
            "nothing binds before confirm"
        );
        assert!(!is_resolved(editor.variable_line(), BASE_VARIABLE));
        assert!(!is_resolved(editor.variable_line(), SECRET));
    });
    let before = transport.requests().len();
    send_graphql(&reopened, cx);
    let sent = sent_since(&transport, before);
    assert!(
        !carries(&sent, SECRET_VALUE) && !carries(&sent, OTHER_SECRET_VALUE),
        "no secret is sent before confirm"
    );

    // The confirm is still up: the user connects.
    let reopened = active_item::<GraphQlEditor>(&workspace, cx).expect("the tab is in front");
    if cx.debug_bounds(CONNECT_CONFIRM_SELECTOR).is_none() {
        cx.update(|window, cx| {
            reopened.update(cx, |editor, cx| editor.connect_workspace(window, cx))
        });
        cx.run_until_parked();
        draw_window(cx);
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    cx.read(|cx| {
        let editor = reopened.read(cx);
        assert_eq!(
            editor.installation_key(),
            Some(folder_b.workspace_key().as_str()),
            "Connect binds it to the open folder"
        );
        assert_line_resolves_both(editor.variable_line(), "the connected tab");
    });
}

/// A History tab survives an app restart (its draft is restored) still bound: it
/// resolves the Global secret in the second launch.
#[gpui::test]
fn test_history_tab_still_resolves_after_a_restart(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    let reopened_id = {
        let (workspace, _transport, cx) = boot(first, &store, Arc::clone(&keychain), Some(&folder));
        let untitled = untitled_graphql(&workspace, cx);
        send_graphql(&untitled, cx);
        cx.update(|_, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace
                    .center_pane()
                    .update(cx, |pane, cx| pane.close_tab(untitled.entity_id(), cx))
            })
        });
        cx.run_until_parked();
        let reopened = reopen_newest::<GraphQlEditor>(cx, &workspace);
        // Let the autosave tick (2 s) save the open tabs' drafts.
        cx.executor().advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
        cx.read(|cx| reopened.read(cx).draft().id)
    };

    let (workspace, transport, cx) = boot(second, &store, keychain, None);
    cx.run_until_parked();
    draw_window(cx);
    let restored = active_item::<GraphQlEditor>(&workspace, cx)
        .expect("the History tab comes back as a GraphQL tab");
    assert_eq!(cx.read(|cx| restored.read(cx).draft().id), reopened_id);
    assert_graphql_bound(&restored, &folder, &transport, BASE, SECRET_VALUE, cx);
}

/// A secret set, and a Global edited, after the History tab opened both reach it without
/// a reopen.
#[gpui::test]
fn test_secret_set_and_global_edited_after_open_re_resolve(cx: &mut TestAppContext) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    let store = shared_store();
    // An Untitled GraphQL send recorded in this folder; the secret has no value yet.
    insert_row(
        &store,
        http_engine::graphql::PROTOCOL,
        &graphql_row(),
        Some(&folder.workspace_key()),
    );
    let (workspace, transport, cx) = boot(cx, &store, keychain, Some(&folder));
    let reopened = reopen_newest::<GraphQlEditor>(cx, &workspace);
    cx.read(|cx| {
        assert!(
            !is_resolved(reopened.read(cx).variable_line(), SECRET),
            "the secret has no value before it is set"
        )
    });

    // No environment: Open Variables edits the globals.
    cx.update(|window, cx| window.dispatch_action(OpenVariables.boxed_clone(), cx));
    cx.run_until_parked();
    draw_window(cx);
    let variables = active_item::<EnvEditor>(&workspace, cx).expect("the globals editor opens");
    variables.update(cx, |editor, cx| {
        assert!(editor.set_secret_value(SECRET, SECRET_VALUE, cx));
        assert!(editor.set_shared_value(BASE_VARIABLE, EDITED_BASE, cx));
    });
    cx.update(|window, cx| window.dispatch_action(SaveVariables.boxed_clone(), cx));
    cx.run_until_parked();
    draw_window(cx);

    cx.read(|cx| assert_line_resolves_both(reopened.read(cx).variable_line(), "after the edits"));
    let before = transport.requests().len();
    send_graphql(&reopened, cx);
    let sent = sent_since(&transport, before);
    assert!(carries(&sent, SECRET_VALUE), "the newly set secret is sent");
    assert!(
        sent.iter()
            .all(|request| request.url.as_str().starts_with(EDITED_BASE)),
        "the edited Global is used"
    );
}

/// With no environment the Global is used; an environment activated later that
/// overrides it wins, and the Global secret still resolves.
#[gpui::test]
fn test_environment_activated_later_overrides_the_global(cx: &mut TestAppContext) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain, Some(&folder));
    let untitled = untitled_graphql(&workspace, cx);
    send_graphql(&untitled, cx);
    let reopened = reopen_newest::<GraphQlEditor>(cx, &workspace);
    assert_graphql_bound(&reopened, &folder, &transport, BASE, SECRET_VALUE, cx);

    select_environment(cx, "Override");
    let reopened = active_item::<GraphQlEditor>(&workspace, cx).unwrap_or(reopened);
    assert_graphql_bound(
        &reopened,
        &folder,
        &transport,
        OVERRIDE_BASE,
        SECRET_VALUE,
        cx,
    );
}

/// With no workspace open, a reopened row has nothing to bind to: its variables stay
/// literal and nothing breaks. Opening the workspace then binds it.
#[gpui::test]
fn test_row_reopened_with_no_workspace_is_literal_until_the_workspace_opens(
    cx: &mut TestAppContext,
) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    let key = folder.workspace_key();
    insert_row(
        &store,
        websocket_editor::PROTOCOL,
        &websocket_row(TEMPLATE),
        Some(&key),
    );
    let (workspace, _transport, cx) = boot(cx, &store, keychain, None);

    let reopened = reopen_newest::<WebSocketEditor>(cx, &workspace);
    cx.read(|cx| {
        let editor = reopened.read(cx);
        assert_eq!(editor.binding().installation_key(), None);
        assert!(!is_resolved(editor.variable_line(), BASE_VARIABLE));
        assert!(!is_resolved(editor.variable_line(), SECRET));
        assert_eq!(editor.draft().url, TEMPLATE, "the variables stay literal");
    });

    open_folder(cx, &workspace, &folder);
    cx.read(|cx| {
        let editor = reopened.read(cx);
        assert_eq!(editor.binding().installation_key(), Some(key.as_str()));
        assert_line_resolves_both(editor.variable_line(), "after the workspace opened");
    });
}

/// The request is still open in its own tab when its row is reopened: the History tab
/// opens beside it as the active tab, and both resolve the Global secret.
#[gpui::test]
fn test_reopening_a_row_of_a_request_still_open_activates_the_history_tab(cx: &mut TestAppContext) {
    let folder = fixture(BASE);
    let keychain = Arc::new(MemorySecretStore::new());
    folder.seed_secret(&keychain, SECRET_VALUE);
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain, Some(&folder));
    let untitled = untitled_graphql(&workspace, cx);
    send_graphql(&untitled, cx);

    let reopened = reopen_newest::<GraphQlEditor>(cx, &workspace);
    assert_ne!(reopened.entity_id(), untitled.entity_id());
    assert_eq!(
        active_item::<GraphQlEditor>(&workspace, cx).map(|editor| editor.entity_id()),
        Some(reopened.entity_id()),
        "the reopened tab is the active one"
    );
    assert_graphql_bound(&reopened, &folder, &transport, BASE, SECRET_VALUE, cx);
    cx.read(|cx| assert_line_resolves_both(untitled.read(cx).variable_line(), "the original tab"));
}
