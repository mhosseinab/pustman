//! OAuth 2.0 tokens are scoped to the workspace an editor is bound to:
//! "Get new access token" stores the token under the bound workspace's installation key,
//! that workspace's send reads it, and a request with the same id opened from another
//! folder — a byte-for-byte copy of the first, the same `pustman.json` id and request id —
//! finds no token and sends nothing. An editor left unbound after the other folder opens
//! can neither send with the token nor obtain one.
//!
//! The app boots through the real `pustman::init_with_store` over an in-memory store,
//! opens temp folders through `WorkspaceOpen`, keeps secrets in a `MemorySecretStore`
//! instead of the OS keychain, and sends through a `FakeTransport` that also plays the
//! identity provider's token endpoint. Every credential is obviously fake.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{
    Auth, Body, Collection, HttpRequest, ItemId, Method, OAuth2Auth, OAuth2Grant, Request,
};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use http_engine::oauth2_tokens::token_key;
use http_engine::{FakeTransport, HttpClient, ResolvedRequest};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use request_editor::RequestEditor;
use request_editor::send::set_http_client;
use secrets::{MemorySecretStore, SecretKey, SecretStore};
use storage::LocalStore;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const TOKEN_URL: &str = "https://idp.example.test/token";
const API_URL: &str = "https://api.example.test/v1/orders";
const ACCESS_TOKEN: &str = "access-token-REDACTED-example-s56w";
const CLIENT_SECRET: &str = "client-secret-REDACTED-example";
const REQUEST_NAME: &str = "Orders";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    workspace_id: ItemId,
    request_id: ItemId,
}

impl Fixture {
    /// This installation's key for the folder (`scope_wiring::workspace_key`).
    fn workspace_key(&self) -> String {
        let canonical = std::fs::canonicalize(&self.root).expect("the fixture folder exists");
        pustman::scope_wiring::workspace_key(&self.workspace_id.to_string(), &canonical)
    }

    /// The keychain key the folder's request keeps its client-credentials token under.
    fn token_key(&self) -> SecretKey {
        token_key(
            &self.workspace_key(),
            &self.request_id,
            &OAuth2Grant::ClientCredentials,
        )
        .expect("the fixture key is a valid keychain key")
    }
}

fn save(root: &Path, item: Item) -> PathBuf {
    workspace_store::save_item(root, &item).expect("the fixture item is written")
}

/// A workspace with one collection holding one request to [`API_URL`] whose auth is a
/// client-credentials grant at [`TOKEN_URL`].
fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let workspace_id = ItemId::new();
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "OAuth workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let request = HttpRequest {
        id: ItemId::new(),
        name: REQUEST_NAME.to_string(),
        method: Method::Get,
        url: API_URL.to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::OAuth2(OAuth2Auth {
            grant: OAuth2Grant::ClientCredentials,
            token_url: TOKEN_URL.to_string(),
            client_id: "client-id-example".to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            ..OAuth2Auth::default()
        }),
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    };
    let request_id = request.id;
    let collection = Collection {
        id: ItemId::new(),
        name: "Shop".to_string(),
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
            body: ItemBody::Request(Request::Http(request)),
            dir: collection_dir,
            path: None,
        },
    );
    Fixture {
        _directory: directory,
        root,
        workspace_id,
        request_id,
    }
}

/// A second folder holding a byte-for-byte copy of `fixture`: the same workspace id and
/// request id, so only the folder tells the two apart.
fn copy_of(fixture: &Fixture) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    copy_tree(&fixture.root, &root);
    Fixture {
        _directory: directory,
        root,
        workspace_id: fixture.workspace_id,
        request_id: fixture.request_id,
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("the copy's directory is created");
    for entry in std::fs::read_dir(from).expect("the directory reads") {
        let path = entry.expect("the entry reads").path();
        let target = to.join(path.file_name().expect("an entry has a name"));
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            std::fs::copy(&path, &target).expect("the file copies");
        }
    }
}

fn token_reply() -> String {
    serde_json::json!({
        "access_token": ACCESS_TOKEN,
        "token_type": "Bearer",
        "expires_in": 3600,
    })
    .to_string()
}

/// Boot the app the way the binary does with a `FakeTransport` client — which answers
/// the token request first, then the API — and `keychain` in place of the OS one.
fn boot(
    cx: &mut TestAppContext,
    keychain: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, FakeTransport, &mut VisualTestContext) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(store)));
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, token_reply().into_bytes());
    for _ in 0..4 {
        transport.push_response(Duration::ZERO, 200, b"ok".to_vec());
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

fn active_editor(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<RequestEditor> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<RequestEditor>().ok())
        })
    })
    .expect("the active tab is a request editor")
}

/// Open the open folder's request through quick open, as a user does.
fn open_request(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
) -> Entity<RequestEditor> {
    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(REQUEST_NAME);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    active_editor(workspace, cx)
}

/// Press the Auth tab's "Get new access token" and let the flow finish.
fn get_new_token(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    let tab = cx.read(|cx| editor.read(cx).auth_tab().clone());
    cx.update(|_, cx| tab.update(cx, |tab, cx| tab.request_oauth2_token(cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn send(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn authorization(request: &ResolvedRequest) -> Option<&str> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case("authorization"))
        .map(|header| header.value.as_str())
}

fn carries_token(requests: &[ResolvedRequest]) -> bool {
    requests.iter().any(|request| {
        request.url.as_str().contains(ACCESS_TOKEN)
            || request
                .headers
                .iter()
                .any(|header| header.value.contains(ACCESS_TOKEN))
    })
}

#[gpui::test]
async fn test_oauth2_token_obtained_in_one_workspace_is_never_found_by_the_same_request_in_another(
    cx: &mut TestAppContext,
) {
    let keychain = Arc::new(MemorySecretStore::new());
    let folder_a = fixture();
    let folder_b = copy_of(&folder_a);
    assert_ne!(
        folder_a.workspace_key(),
        folder_b.workspace_key(),
        "two folders never share an installation key"
    );
    let (workspace, transport, cx) = boot(cx, keychain.clone());

    // Workspace A: obtain a token, then send with it.
    open_folder(cx, &workspace, &folder_a);
    let editor_a = open_request(cx, &workspace);
    assert_eq!(
        cx.read(|cx| editor_a.read(cx).installation_key().map(str::to_owned)),
        Some(folder_a.workspace_key()),
        "the editor is bound to folder A"
    );
    get_new_token(&editor_a, cx);
    let requests = transport.requests();
    assert_eq!(requests.len(), 1, "the token request went out");
    assert!(
        requests
            .first()
            .is_some_and(|request| request.url.as_str() == TOKEN_URL),
        "the first request is the token request"
    );
    assert!(
        keychain.get(&folder_a.token_key()).is_ok(),
        "the token is stored under folder A's key"
    );
    assert!(
        keychain.get(&folder_b.token_key()).is_err(),
        "nothing is stored under folder B's key"
    );
    send(&editor_a, cx);
    let requests = transport.requests();
    assert_eq!(requests.len(), 2, "folder A's send went out");
    let sent = requests.get(1).expect("the send was recorded");
    assert!(sent.url.as_str().starts_with(API_URL));
    assert_eq!(
        authorization(sent),
        Some(format!("Bearer {ACCESS_TOKEN}").as_str()),
        "folder A's send carries folder A's token"
    );

    // Folder B opens: folder A's tab is left unbound, and can neither send with the
    // token nor obtain one.
    open_folder(cx, &workspace, &folder_b);
    assert_eq!(
        cx.read(|cx| editor_a.read(cx).installation_key().map(str::to_owned)),
        None,
        "folder A's tab is unbound while folder B is open"
    );
    send(&editor_a, cx);
    get_new_token(&editor_a, cx);
    assert_eq!(
        transport.requests().len(),
        2,
        "an unbound tab neither sends with a token nor requests one"
    );

    // The same request id opened from folder B finds no token.
    let tab_a = editor_a.entity_id();
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.close_tab(tab_a, cx));
        });
    });
    cx.run_until_parked();
    let editor_b = open_request(cx, &workspace);
    assert_ne!(
        editor_b.entity_id(),
        tab_a,
        "folder B's request opens a tab of its own"
    );
    assert_eq!(
        cx.read(|cx| editor_b.read(cx).draft().id),
        folder_a.request_id,
        "folder B's request has folder A's request id"
    );
    assert_eq!(
        cx.read(|cx| editor_b.read(cx).installation_key().map(str::to_owned)),
        Some(folder_b.workspace_key()),
        "the editor is bound to folder B"
    );
    send(&editor_b, cx);
    assert_eq!(
        transport.requests().len(),
        2,
        "folder B's send fails with no token before anything goes out"
    );
    let all = transport.requests();
    assert!(
        !carries_token(all.get(2..).unwrap_or_default()),
        "no later request carries folder A's token"
    );
    assert!(
        keychain.get(&folder_b.token_key()).is_err(),
        "still nothing is stored under folder B's key"
    );
}
