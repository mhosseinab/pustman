//! WebSocket and Socket.IO tabs are wired into the workspace like HTTP tabs: a
//! WebSocket tab opened from a workspace connects with the active environment's
//! `{{var}}` in its URL and a keychain secret in a header; a fresh session tab binds to
//! the open folder; a tab reopened from History attaches in its recorded folder and is
//! only offered a Connect elsewhere, never connecting a socket on its own; and a bound
//! session tab comes back bound after a relaunch.
//!
//! Every test boots through the real `pustman::init_with_store`, opens temp folders
//! through `WorkspaceOpen` and keeps secrets in a `MemorySecretStore`. Every value is
//! obviously fake.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{
    Auth, Collection, Environment, ItemId, KeyValue, Request, Variable, VariableKind,
    WebSocketRequest,
};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::environment::SelectEnvironment;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use pustman_actions::workspace::{NewSocketIoRequest, NewWebSocketRequest};
use request_editor::HistoryOrigin;
use request_editor::socketio_editor::SocketIoEditor;
use request_editor::websocket_editor::{ConnectionState, WebSocketEditor};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::LocalStore;
use ui::test_support::draw_window;
use websocket_client::test_echo_server::TestEchoServer;
use workspace::{SAVE_DEBOUNCE, Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const FAKE_SECRET: &str = "token-REDACTED-example-s65s";
const REQUEST_NAME: &str = "Echo socket";
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    workspace_id: ItemId,
    environment_id: ItemId,
    request_id: ItemId,
}

impl Fixture {
    fn workspace_key(&self) -> String {
        let canonical = std::fs::canonicalize(&self.root).expect("the fixture folder exists");
        pustman::scope_wiring::workspace_key(&self.workspace_id.to_string(), &canonical)
    }

    fn secret_key(&self) -> SecretKey {
        SecretKey::new(
            self.workspace_key(),
            self.environment_id.to_string(),
            "token",
        )
        .expect("the fixture ids are valid keychain ids")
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

fn websocket_request(url: &str) -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: REQUEST_NAME.to_string(),
        url: url.to_string(),
        headers: vec![KeyValue {
            key: "X-Token".to_string(),
            value: Some("{{token}}".to_string()),
            description: None,
            enabled: true,
            extra: BTreeMap::new(),
        }],
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// A workspace with a "Dev" environment (`socket_base` = `socket_base`, the secret
/// `token`) and a collection holding one WebSocket request to `{{socket_base}}/` that
/// sends `X-Token: {{token}}`.
fn fixture(socket_base: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let workspace_id = ItemId::new();
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "Session workspace",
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
            variable("socket_base", Some(socket_base), VariableKind::Default),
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
    let request = websocket_request("{{socket_base}}/");
    let request_id = request.id;
    let collection = Collection {
        id: ItemId::new(),
        name: "Sockets".to_string(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: vec![request_id],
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
            body: ItemBody::Request(Request::WebSocket(request)),
            dir: collection_dir,
            path: None,
        },
    );
    Fixture {
        _directory: directory,
        root,
        workspace_id,
        environment_id,
        request_id,
    }
}

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn boot<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
    keychain: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(store))));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    cx.update(|_window, cx| secret_values::install_inputs(cx, SecretInputs { store: keychain }));
    (workspace, cx)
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

async fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let mut waited = Duration::ZERO;
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(waited < WAIT, "{what}");
        cx.executor().timer(POLL).await;
        waited += POLL;
    }
}

fn websocket_key(editor: &Entity<WebSocketEditor>, cx: &VisualTestContext) -> Option<String> {
    cx.read(|cx| {
        editor
            .read(cx)
            .binding()
            .installation_key()
            .map(str::to_owned)
    })
}

fn add_tab<T: workspace::Item>(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    editor: Entity<T>,
) {
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor, cx));
        });
    });
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
async fn test_websocket_tab_connects_with_its_workspaces_environment_variable_and_keychain_secret(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let keychain = Arc::new(MemorySecretStore::new());
    let store = shared_store();
    let (workspace, cx) = boot(cx, &store, Arc::clone(&keychain));
    let handle = cx.read(gpui_tokio::Tokio::handle);
    let server = TestEchoServer::start(&handle).expect("the echo server binds a loopback port");
    let socket_base = server.url("/");
    let folder = fixture(socket_base.trim_end_matches('/'));
    keychain
        .set(&folder.secret_key(), &SecretValue::new(FAKE_SECRET))
        .expect("the fixture secret stores");

    open_folder(cx, &workspace, &folder);
    select_environment(cx, "Dev");
    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(REQUEST_NAME);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_item::<WebSocketEditor>(&workspace, cx)
        .expect("quick open opens the saved WebSocket request in its own tab");
    assert_eq!(cx.read(|cx| editor.read(cx).draft().id), folder.request_id);
    assert_eq!(
        websocket_key(&editor, cx),
        Some(folder.workspace_key()),
        "the WebSocket tab is bound to the folder it was opened from"
    );
    assert!(
        matches!(
            cx.read(|cx| editor.read(cx).state().clone()),
            ConnectionState::Idle
        ),
        "binding never connects the socket"
    );

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    wait_until(
        cx,
        "the WebSocket tab never connected with its resolved URL",
        |cx| cx.read(|cx| matches!(editor.read(cx).state(), ConnectionState::Connected { .. })),
    )
    .await;
    let upgrades = server.upgrades();
    let upgrade = upgrades.first().expect("the server saw the upgrade");
    assert!(
        upgrade
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("x-token") && value == FAKE_SECRET),
        "the keychain secret resolves into the header the session sends"
    );
}

#[gpui::test]
fn test_fresh_session_tabs_bind_to_the_open_folder(cx: &mut TestAppContext) {
    let keychain = Arc::new(MemorySecretStore::new());
    let store = shared_store();
    let (workspace, cx) = boot(cx, &store, keychain);
    let folder = fixture("ws://socket.example.test");
    open_folder(cx, &workspace, &folder);

    cx.dispatch_action(NewWebSocketRequest);
    cx.run_until_parked();
    let websocket = active_item::<WebSocketEditor>(&workspace, cx).expect("a WebSocket tab opened");
    assert_eq!(websocket_key(&websocket, cx), Some(folder.workspace_key()));

    cx.dispatch_action(NewSocketIoRequest);
    cx.run_until_parked();
    let socketio = active_item::<SocketIoEditor>(&workspace, cx).expect("a Socket.IO tab opened");
    assert_eq!(
        cx.read(|cx| socketio
            .read(cx)
            .binding()
            .installation_key()
            .map(str::to_owned)),
        Some(folder.workspace_key()),
        "a fresh Socket.IO tab binds to the open folder like an HTTP tab"
    );
}

#[gpui::test]
fn test_history_session_tab_attaches_in_its_recorded_folder_and_is_asked_about_elsewhere(
    cx: &mut TestAppContext,
) {
    let keychain = Arc::new(MemorySecretStore::new());
    let store = shared_store();
    let (workspace, cx) = boot(cx, &store, keychain);
    let folder = fixture("ws://socket.example.test");
    open_folder(cx, &workspace, &folder);

    let here = HistoryOrigin {
        installation_key: folder.workspace_key(),
        recorded_id: folder.request_id,
    };
    let attached = cx.update(|window, cx| {
        cx.new(|cx| {
            WebSocketEditor::from_history(websocket_request("{{socket_base}}/"), here, window, cx)
        })
    });
    add_tab(cx, &workspace, attached.clone());
    assert_eq!(
        websocket_key(&attached, cx),
        Some(folder.workspace_key()),
        "a History tab recorded in the open folder attaches to it"
    );

    let elsewhere = HistoryOrigin {
        installation_key: "another-folder-key".to_string(),
        recorded_id: folder.request_id,
    };
    let asked = cx.update(|window, cx| {
        cx.new(|cx| {
            SocketIoEditor::from_history(
                api_model::SocketIoRequest {
                    id: ItemId::new(),
                    name: "Elsewhere".to_string(),
                    url: "{{socket_base}}".to_string(),
                    path: "/socket.io".to_string(),
                    namespace: "/".to_string(),
                    headers: Vec::new(),
                    auth_payload: String::new(),
                    handshake_timeout_ms: None,
                    listen: Vec::new(),
                    all_events: true,
                    saved_emits: Vec::new(),
                    extra: BTreeMap::new(),
                },
                elsewhere,
                window,
                cx,
            )
        })
    });
    add_tab(cx, &workspace, asked.clone());
    cx.read(|cx| {
        let editor = asked.read(cx);
        assert_eq!(
            editor.binding().installation_key(),
            None,
            "a History tab from another folder stays detached"
        );
        assert!(
            editor.workspace_connect().is_offer(),
            "and is offered a Connect, as an HTTP History tab is"
        );
        assert!(
            matches!(editor.state(), ConnectionState::Idle),
            "no socket opens on its own"
        );
    });
}

#[gpui::test]
fn test_bound_websocket_tab_comes_back_bound_after_a_relaunch(cx: &mut TestAppContext) {
    const EDITED_URL: &str = "{{socket_base}}/edited";
    let store = shared_store();
    let folder = fixture("ws://socket.example.test");
    let keychain = Arc::new(MemorySecretStore::new());

    let (workspace, cx) = boot(cx, &store, Arc::clone(&keychain));
    open_folder(cx, &workspace, &folder);
    cx.dispatch_action(NewWebSocketRequest);
    cx.run_until_parked();
    let editor = active_item::<WebSocketEditor>(&workspace, cx).expect("a WebSocket tab opened");
    cx.update(|_, cx| {
        let url_bar = editor.read(cx).url_bar().clone();
        url_bar.update(cx, |bar, cx| bar.set_url(EDITED_URL, cx));
    });
    cx.run_until_parked();
    let saved_id = cx.read(|cx| editor.read(cx).draft().id);
    cx.executor()
        .advance_clock(SAVE_DEBOUNCE + Duration::from_millis(100));
    cx.run_until_parked();

    cx.update(|_window, cx| {
        pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store)))
    });
    let (relaunched, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let rebuilt = active_item::<WebSocketEditor>(&relaunched, cx)
        .expect("the WebSocket tab comes back after the relaunch");
    let (draft, restore_key) = cx.read(|cx| {
        let editor = rebuilt.read(cx);
        (
            editor.draft().clone(),
            editor.restore_binding().map(str::to_owned),
        )
    });
    assert_eq!(draft.id, saved_id, "the tab rebuilds under its own id");
    assert_eq!(draft.url, EDITED_URL, "the edited URL comes back");
    assert_eq!(
        restore_key,
        Some(folder.workspace_key()),
        "the tab remembers the folder it was bound to"
    );

    open_folder(cx, &relaunched, &folder);
    assert_eq!(
        websocket_key(&rebuilt, cx),
        Some(folder.workspace_key()),
        "reopening that folder binds the edited tab again"
    );
}
