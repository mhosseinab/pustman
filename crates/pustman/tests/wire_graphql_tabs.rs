//! GraphQL tabs are wired into the app like HTTP tabs: a GraphQL tab opened from
//! a workspace resolves the active environment's `{{var}}` and a keychain secret into the
//! body it sends; it carries the workspace's installation key, so "Get new access token"
//! from its Auth tab stores the OAuth 2.0 token where its sends read it — and a
//! byte-for-byte copy of the folder can neither use nor obtain that token; and an open
//! GraphQL tab survives a relaunch.
//!
//! Every test boots through the real `pustman::init_with_store` over an in-memory store,
//! opens temp folders through `WorkspaceOpen`, keeps secrets in a `MemorySecretStore`
//! instead of the OS keychain, and sends through a `FakeTransport` (which also plays the
//! identity provider's token endpoint). Every value is obviously fake.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{
    Auth, Collection, Environment, GraphQlRequest, ItemId, OAuth2Auth, OAuth2Grant, Request,
    Variable, VariableKind,
};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use http_engine::oauth2_tokens::{OAuthTokenMissing, token_key};
use http_engine::{FakeTransport, HttpClient, RequestBody, ResolvedRequest};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::environment::SelectEnvironment;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use pustman_actions::workspace::NewGraphQlRequest;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::send::set_http_client;
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::LocalStore;
use ui::test_support::draw_window;
use workspace::{SAVE_DEBOUNCE, Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

/// The obviously fake secret the keychain holds (`.agents/rules/tests.md`).
const FAKE_SECRET: &str = "token-REDACTED-example-s59x";
const BASE_URL: &str = "https://graphql.example.test";
const REGION: &str = "eu-example-1";
const REQUEST_NAME: &str = "Viewer query";

const TOKEN_URL: &str = "https://idp.example.test/token";
const ACCESS_TOKEN: &str = "access-token-REDACTED-example-s59x";
const CLIENT_SECRET: &str = "client-secret-REDACTED-example";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    workspace_id: ItemId,
    environment_id: ItemId,
    request_id: ItemId,
}

impl Fixture {
    /// This installation's key for the folder (`scope_wiring::workspace_key`).
    fn workspace_key(&self) -> String {
        let canonical = std::fs::canonicalize(&self.root).expect("the fixture folder exists");
        pustman::scope_wiring::workspace_key(&self.workspace_id.to_string(), &canonical)
    }

    /// Where the keychain keeps the environment's `token` secret for this folder.
    fn secret_key(&self) -> SecretKey {
        SecretKey::new(
            self.workspace_key(),
            self.environment_id.to_string(),
            "token",
        )
        .expect("the fixture ids are valid keychain ids")
    }

    /// Where the keychain keeps the request's client-credentials token for this folder.
    fn token_key(&self) -> SecretKey {
        token_key(
            &self.workspace_key(),
            &self.request_id,
            &OAuth2Grant::ClientCredentials,
        )
        .expect("the fixture key is a valid keychain key")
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

/// A workspace with a "Dev" environment (`base_url`, `region` and the secret `token`,
/// whose only value is the keychain's) and one collection holding one GraphQL request to
/// `{{base_url}}/graphql` whose variables use `{{region}}` and `{{token}}`, with `auth`.
fn fixture(auth: Auth) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let workspace_id = ItemId::new();
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "GraphQL workspace",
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
            variable("base_url", Some(BASE_URL), VariableKind::Default),
            variable("region", Some(REGION), VariableKind::Default),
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
        auth,
        query: "query Viewer($region: String, $key: String) { viewer(region: $region, key: $key) { id } }"
            .to_string(),
        variables: r#"{"region": "{{region}}", "key": "{{token}}"}"#.to_string(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let request_id = request.id;
    let collection = Collection {
        id: ItemId::new(),
        name: "Graph".to_string(),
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
        request_id,
    }
}

/// A client-credentials grant at [`TOKEN_URL`].
fn oauth2_auth() -> Auth {
    Auth::OAuth2(OAuth2Auth {
        grant: OAuth2Grant::ClientCredentials,
        token_url: TOKEN_URL.to_string(),
        client_id: "client-id-example".to_string(),
        client_secret: CLIENT_SECRET.to_string(),
        ..OAuth2Auth::default()
    })
}

/// A second folder holding a byte-for-byte copy of `fixture`: the same workspace,
/// environment and request ids, so only the folder tells the two apart.
fn copy_of(fixture: &Fixture) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    copy_tree(&fixture.root, &root);
    Fixture {
        _directory: directory,
        root,
        workspace_id: fixture.workspace_id,
        environment_id: fixture.environment_id,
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

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn token_reply() -> String {
    serde_json::json!({
        "access_token": ACCESS_TOKEN,
        "token_type": "Bearer",
        "expires_in": 3600,
    })
    .to_string()
}

/// Boot the app the way the binary does with a `FakeTransport` client — answering the
/// token request first when `with_token_reply` — and `keychain` in place of the OS one.
fn boot<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
    keychain: Arc<MemorySecretStore>,
    with_token_reply: bool,
) -> (Entity<Workspace>, FakeTransport, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(store))));
    let transport = FakeTransport::new(cx.executor());
    if with_token_reply {
        transport.push_response(Duration::ZERO, 200, token_reply().into_bytes());
    }
    for _ in 0..4 {
        transport.push_response(Duration::ZERO, 200, br#"{"data":{}}"#.to_vec());
    }
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(|cx| set_http_client(client, cx));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    // Replace the OS keychain the store landing installed: tests never touch it.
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

/// Pick the environment named `name` the way a user does: the picker, a query, Enter.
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

fn active_graphql_editor(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<GraphQlEditor>> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<GraphQlEditor>().ok())
        })
    })
}

/// Open the open folder's GraphQL request through quick open, as a user does.
fn open_request(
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
    active_graphql_editor(workspace, cx).expect("the active tab is a GraphQL editor")
}

fn close_tab(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    editor: &Entity<GraphQlEditor>,
) {
    let tab = editor.entity_id();
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.close_tab(tab, cx));
        });
    });
    cx.run_until_parked();
}

fn send(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    draw_window(cx);
}

/// Press the Auth tab's "Get new access token" and let the flow finish.
fn get_new_token(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    let tab = cx.read(|cx| editor.read(cx).auth_tab().clone());
    cx.update(|_, cx| tab.update(cx, |tab, cx| tab.request_oauth2_token(cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn installation_key(editor: &Entity<GraphQlEditor>, cx: &VisualTestContext) -> Option<String> {
    cx.read(|cx| editor.read(cx).installation_key().map(str::to_owned))
}

fn body_text(request: &ResolvedRequest) -> String {
    match &request.body {
        RequestBody::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        _ => String::new(),
    }
}

fn authorization(request: &ResolvedRequest) -> Option<&str> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case("authorization"))
        .map(|header| header.value.as_str())
}

/// Whether any of `requests` carries `needle` in its URL, a header or its body.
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

#[gpui::test]
fn test_graphql_tab_sends_the_environment_variable_and_keychain_secret_of_its_workspace(
    cx: &mut TestAppContext,
) {
    let folder_a = fixture(Auth::None);
    let folder_b = copy_of(&folder_a);
    let keychain = Arc::new(MemorySecretStore::new());
    keychain
        .set(&folder_a.secret_key(), &SecretValue::new(FAKE_SECRET))
        .expect("the fixture secret stores");
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain, false);

    open_folder(cx, &workspace, &folder_a);
    select_environment(cx, "Dev");
    let editor = open_request(cx, &workspace);
    assert_eq!(
        installation_key(&editor, cx),
        Some(folder_a.workspace_key()),
        "the GraphQL tab is bound to the folder it was opened from"
    );
    send(&editor, cx);

    let requests = transport.requests();
    assert_eq!(requests.len(), 1, "the GraphQL request went out");
    let sent = requests.first().expect("the send was recorded");
    assert_eq!(
        sent.url.as_str(),
        format!("{BASE_URL}/graphql"),
        "the environment's `base_url` resolves in the URL"
    );
    let body = body_text(sent);
    assert!(
        body.contains(&format!("\"region\": \"{REGION}\"")),
        "the environment's `region` resolves in the variables: {body}"
    );
    assert!(
        body.contains(&format!("\"key\": \"{FAKE_SECRET}\"")),
        "the secret resolves from the keychain into the body at send"
    );

    // A byte-for-byte copy of the folder opens: the tab is left unbound and its send
    // never carries folder A's secret.
    open_folder(cx, &workspace, &folder_b);
    assert_eq!(
        installation_key(&editor, cx),
        None,
        "folder A's GraphQL tab is unbound while folder B is open"
    );
    send(&editor, cx);
    let requests = transport.requests();
    assert!(
        !carries(requests.get(1..).unwrap_or_default(), FAKE_SECRET),
        "an unbound GraphQL tab never sends folder A's secret"
    );

    // Folder B's own GraphQL tab (same ids) binds to B and finds no secret for B.
    close_tab(cx, &workspace, &editor);
    select_environment(cx, "Dev");
    let editor_b = open_request(cx, &workspace);
    assert_eq!(
        installation_key(&editor_b, cx),
        Some(folder_b.workspace_key()),
        "folder B's GraphQL tab is bound to folder B"
    );
    send(&editor_b, cx);
    assert!(
        cx.read(|cx| {
            editor_b
                .read(cx)
                .unresolved_warning()
                .is_some_and(|warning| warning.names().iter().any(|name| name == "token"))
        }),
        "folder B holds no `token` secret, so its send warns instead of going out"
    );
    assert!(
        !carries(
            transport.requests().get(1..).unwrap_or_default(),
            FAKE_SECRET
        ),
        "folder B's GraphQL tab never resolves folder A's secret"
    );
}

#[gpui::test]
fn test_graphql_tab_obtains_and_sends_its_workspaces_oauth2_token(cx: &mut TestAppContext) {
    let folder_a = fixture(oauth2_auth());
    let folder_b = copy_of(&folder_a);
    let keychain = Arc::new(MemorySecretStore::new());
    // Each folder holds its own `token` secret and both select "Dev", so every variable
    // resolves in either folder and only the OAuth token decides whether a send goes out.
    keychain
        .set(&folder_a.secret_key(), &SecretValue::new(FAKE_SECRET))
        .expect("the fixture secret stores");
    keychain
        .set(&folder_b.secret_key(), &SecretValue::new(FAKE_SECRET))
        .expect("the fixture secret stores");
    let store = shared_store();
    let (workspace, transport, cx) = boot(cx, &store, keychain.clone(), true);

    open_folder(cx, &workspace, &folder_a);
    select_environment(cx, "Dev");
    let editor = open_request(cx, &workspace);
    assert_eq!(
        installation_key(&editor, cx),
        Some(folder_a.workspace_key()),
        "the GraphQL tab is bound to folder A"
    );
    get_new_token(&editor, cx);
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
        cx.read(|cx| editor.read(cx).inline_error().is_none()),
        "Get new access token runs from a GraphQL tab instead of being refused"
    );
    send(&editor, cx);
    let requests = transport.requests();
    assert_eq!(requests.len(), 2, "the GraphQL send went out");
    let sent = requests.get(1).expect("the send was recorded");
    assert_eq!(sent.url.as_str(), format!("{BASE_URL}/graphql"));
    assert_eq!(
        authorization(sent),
        Some(format!("Bearer {ACCESS_TOKEN}").as_str()),
        "the GraphQL send carries the token obtained from its own Auth tab"
    );

    // Folder B (a copy, same request id) opens: folder A's tab is unbound and can
    // neither send with the token nor obtain one.
    open_folder(cx, &workspace, &folder_b);
    assert_eq!(installation_key(&editor, cx), None);
    send(&editor, cx);
    get_new_token(&editor, cx);
    assert_eq!(
        transport.requests().len(),
        2,
        "an unbound GraphQL tab neither sends with a token nor requests one"
    );

    // Folder B's own tab of the same request resolves every variable, finds no token
    // under B's key and sends nothing.
    close_tab(cx, &workspace, &editor);
    select_environment(cx, "Dev");
    let editor_b = open_request(cx, &workspace);
    assert_eq!(
        installation_key(&editor_b, cx),
        Some(folder_b.workspace_key()),
        "folder B's GraphQL tab is bound to folder B"
    );
    send(&editor_b, cx);
    assert!(
        cx.read(|cx| editor_b.read(cx).unresolved_warning().is_none()),
        "every variable of folder B's tab resolves: the send is not stopped by a warning"
    );
    assert_eq!(
        cx.read(|cx| {
            editor_b
                .read(cx)
                .inline_error()
                .map(|error| error.message.clone())
        }),
        Some(OAuthTokenMissing::NoToken.user_message()),
        "folder B's GraphQL send fails on the missing OAuth token, not on anything earlier"
    );
    assert_eq!(
        transport.requests().len(),
        2,
        "folder B's GraphQL send fails with no token before anything goes out"
    );
    assert!(
        !carries(
            transport.requests().get(2..).unwrap_or_default(),
            ACCESS_TOKEN
        ),
        "no later request carries folder A's token"
    );
    assert!(
        keychain.get(&folder_b.token_key()).is_err(),
        "nothing is stored under folder B's key"
    );
}

/// Let the debounced save — and one autosave tick — write through.
fn settle(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(SAVE_DEBOUNCE + Duration::from_millis(100));
    cx.run_until_parked();
}

#[gpui::test]
fn test_graphql_tab_survives_a_relaunch_with_its_draft(cx: &mut TestAppContext) {
    const EDITED_URL: &str = "https://graphql.example.test/v1?draft=edited";
    const EDITED_QUERY: &str = "query Edited { viewer { id } }";
    let store = shared_store();

    // Launch 1: the app's init order, then a new GraphQL tab edited after it opened.
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store))));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    let editor =
        active_graphql_editor(&workspace, cx).expect("NewGraphQlRequest opened a GraphQL tab");
    cx.update(|_, cx| {
        let url_bar = editor.read(cx).url_bar().clone();
        url_bar.update(cx, |bar, cx| bar.set_url(EDITED_URL, cx));
        let query = editor.read(cx).query_input().clone();
        query.update(cx, |area, cx| area.set_text(EDITED_QUERY, cx));
    });
    cx.run_until_parked();
    let saved_id = cx.read(|cx| editor.read(cx).draft().id);
    settle(cx);

    // Launch 2: a fresh init over the same store; the GraphQL tab must come back.
    cx.update(|_window, cx| {
        pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store)))
    });
    let (relaunched, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();

    let (tab_count, no_missing_toast) = cx.read(|cx| {
        relaunched.read_with(cx, |workspace, cx| {
            (
                workspace.center_pane().read(cx).item_ids().len(),
                workspace.toasts().read(cx).is_empty(),
            )
        })
    });
    assert_eq!(
        tab_count, 1,
        "the GraphQL tab comes back after the relaunch"
    );
    assert!(
        no_missing_toast,
        "the GraphQL kind claims the tab, so no missing-items toast shows"
    );
    let rebuilt = active_graphql_editor(&relaunched, cx)
        .expect("the restored tab is a GraphQL tab, not an HTTP one or a missing item");
    let draft = cx.read(|cx| rebuilt.read(cx).draft().clone());
    assert_eq!(
        draft.id, saved_id,
        "the tab rebuilds under its own request id"
    );
    assert_eq!(draft.url, EDITED_URL, "the saved URL comes back");
    assert_eq!(draft.query, EDITED_QUERY, "the saved query comes back");
}
