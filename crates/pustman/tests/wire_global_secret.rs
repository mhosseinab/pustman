//! A Global-scope secret set by the user resolves at send, through every real way of
//! setting it: the variable line's "Set it…", the failed send's "Set <name>", the
//! variables editor opened on the globals, and a value already in the keychain when
//! the app starts. Each path then has to clear what said the secret was missing — the
//! warning bar, the variable line — without reopening the tab, and the send has to
//! carry the value.
//!
//! The secret lives in the globals while an environment is active: "Set it…" used to
//! open the active environment's editor, which has no row for a Global secret, so the
//! value could not be set from there at all.
//!
//! Every test boots through the real `pustman::init_with_store` over an in-memory store,
//! opens a temp workspace folder through `WorkspaceOpen`, and replaces the OS keychain
//! with a `MemorySecretStore` — the real keychain is never touched. Sends go through a
//! `FakeTransport` (`.agents/rules/tests.md`). Every value is obviously fake.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{
    Auth, Body, Collection, Environment, HttpRequest, ItemId, Method, Request, Variable,
    VariableKind,
};
use environment_picker::env_editor::{EnvEditor, Open as OpenVariables, Save as SaveVariables};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{Action, AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient, ResolvedRequest};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::environment::SelectEnvironment;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use request_editor::RequestEditor;
use request_editor::send::set_http_client;
use request_editor::variable_line::EntryState;
use response_viewer::set_secret::{RESEND_BUTTON_SELECTOR, set_button_selector};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::LocalStore;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

/// The obviously fake secret (`.agents/rules/tests.md`).
const FAKE_SECRET: &str = "token-REDACTED-example";

const BASE: &str = "https://api.example.test";

/// The Global secret the request's Bearer token uses.
const SECRET: &str = "gh_api_key";

const REQUEST_NAME: &str = "Viewer";

/// The control that fixes the secret, wherever the notice showing it puts it.
const FIX_SELECTOR: &str = "variable-fix-gh_api_key";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    workspace_id: ItemId,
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

/// Globals `base` and the secret `gh_api_key` (no value anywhere but the keychain), an
/// environment Alpha that does not define the secret, and a collection whose request
/// sends `{{gh_api_key}}` as its Bearer token.
fn fixture_workspace() -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let workspace_id = ItemId::new();
    let globals = serde_json::to_value(vec![
        variable("base", Some(BASE), VariableKind::Default),
        variable(SECRET, None, VariableKind::Secret),
    ])
    .expect("the globals serialize");
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "Global secret workspace",
        "format_version": "1.0",
        "variables": globals,
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");

    let alpha = Environment {
        id: ItemId::new(),
        name: "Alpha".to_string(),
        variables: vec![variable("region", Some("eu"), VariableKind::Default)],
        extra: BTreeMap::new(),
    };
    save(
        &root,
        Item {
            body: ItemBody::Environment(alpha),
            dir: PathBuf::from("environments"),
            path: None,
        },
    );

    let request = HttpRequest {
        id: ItemId::new(),
        name: REQUEST_NAME.to_string(),
        method: Method::Get,
        url: "{{base}}/user".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Bearer {
            token: Some(format!("{{{{{SECRET}}}}}")),
            extra: BTreeMap::new(),
        },
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    };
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

fn save(root: &Path, item: Item) -> PathBuf {
    workspace_store::save_item(root, &item).expect("the fixture item is written")
}

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

/// The keychain key the app keeps the Global secret under for this folder — the
/// workspace key the wire derives, the globals' scope id, the variable's name.
fn global_secret_key(fixture: &Fixture) -> SecretKey {
    let canonical = std::fs::canonicalize(&fixture.root).expect("the fixture folder exists");
    let workspace_key =
        pustman::scope_wiring::workspace_key(&fixture.workspace_id.to_string(), &canonical);
    SecretKey::new(workspace_key, "globals", SECRET).expect("the key is representable")
}

/// Boot the app the way the binary does, over a fresh store, with a `FakeTransport`
/// client and `keychain` in place of the OS one, then open the fixture folder.
fn boot<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
    keychain: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, FakeTransport, &'a mut VisualTestContext) {
    let store = shared_store();
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store))));
    let transport = FakeTransport::new(cx.executor());
    for _ in 0..2 {
        transport.push_response(Duration::ZERO, 200, b"ok".to_vec());
    }
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(|cx| set_http_client(client, cx));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    let keychain: Arc<dyn SecretStore> = keychain;
    cx.update(|_window, cx| secret_values::install_inputs(cx, SecretInputs { store: keychain }));
    let opened = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = fixture.root.clone();
    cx.update(|_, cx| opened.update(cx, |opener, cx| opener.open_folder(root, cx)));
    cx.run_until_parked();
    draw_window(cx);
    (workspace, transport, cx)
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
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<RequestEditor>().ok())
        })
    })
    .expect("the active tab is the request")
}

fn send(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn click(cx: &mut VisualTestContext, selector: String) {
    let bounds = cx
        .debug_bounds(selector.clone().leak())
        .unwrap_or_else(|| panic!("{selector} is on screen"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn shown(cx: &mut VisualTestContext, selector: String) -> bool {
    cx.debug_bounds(selector.leak()).is_some()
}

/// The variables editor tab in front, if one is.
fn variables_editor(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<EnvEditor>> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<EnvEditor>().ok())
        })
    })
}

/// Type the fake value into the open editor's `gh_api_key` secret field and save, the
/// way the user does — asserting the editor is the globals' and has that row.
fn set_in_globals_editor(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    let editor = variables_editor(workspace, cx).expect("the variables editor is open");
    assert_eq!(
        cx.read(|cx| editor.read(cx).title()).as_ref(),
        "Globals",
        "the secret's own scope opens, not the active environment"
    );
    editor.update(cx, |editor, cx| {
        assert!(
            editor.set_secret_value(SECRET, FAKE_SECRET, cx),
            "the globals' editor has the secret's row"
        );
    });
    cx.update(|window, cx| window.dispatch_action(SaveVariables.boxed_clone(), cx));
    cx.run_until_parked();
    draw_window(cx);
}

fn line_state(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> EntryState {
    cx.read(|cx| {
        editor
            .read(cx)
            .variable_line()
            .iter()
            .find(|entry| entry.name == SECRET)
            .map(|entry| entry.state.clone())
            .expect("the secret is on the variable line")
    })
}

fn bar_shows(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> bool {
    cx.read(|cx| editor.read(cx).unresolved_warning().is_some())
}

fn carries_secret(requests: &[ResolvedRequest]) -> bool {
    requests.iter().any(|request| {
        request
            .headers
            .iter()
            .any(|header| header.value.contains(FAKE_SECRET))
    })
}

/// The secret's state is "missing" everywhere the user looks, as the report showed.
fn assert_missing(editor: &Entity<RequestEditor>, cx: &VisualTestContext) {
    assert!(
        matches!(line_state(editor, cx), EntryState::Unresolved { .. }),
        "nothing stored yet: the line says the secret has no value"
    );
}

/// After the set: the line resolves, the bar is gone, and a send carries the value —
/// with no reopen of the tab.
fn assert_resolved_and_sent(
    editor: &Entity<RequestEditor>,
    transport: &FakeTransport,
    keychain: &MemorySecretStore,
    fixture: &Fixture,
    cx: &mut VisualTestContext,
) {
    assert_eq!(
        keychain
            .get(&global_secret_key(fixture))
            .map(|value| value.expose().to_string())
            .ok()
            .as_deref(),
        Some(FAKE_SECRET),
        "the value is in the keychain under the key send-time resolution reads"
    );
    assert!(
        matches!(
            line_state(editor, cx),
            EntryState::Resolved { secret: true, .. }
        ),
        "the line resolves the secret, masked"
    );
    assert!(!bar_shows(editor, cx), "no warning bar is left");
    assert!(!shown(cx, FIX_SELECTOR.to_string()), "nothing offers a fix");
    send(editor, cx);
    assert!(!bar_shows(editor, cx), "the send is not held back");
    assert!(
        carries_secret(&transport.requests()),
        "the send carries the Global secret"
    );
}

#[gpui::test]
fn test_set_it_on_the_line_sets_a_global_secret_while_an_environment_is_active(
    cx: &mut TestAppContext,
) {
    let fixture = fixture_workspace();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, transport, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    select_environment(cx, "Alpha");
    let editor = open_request(cx, &workspace);
    assert_missing(&editor, cx);

    click(cx, FIX_SELECTOR.to_string());
    set_in_globals_editor(&workspace, cx);

    assert_resolved_and_sent(&editor, &transport, &keychain, &fixture, cx);
}

#[gpui::test]
fn test_set_from_the_held_back_send_and_the_failed_send_sets_a_global_secret(
    cx: &mut TestAppContext,
) {
    let fixture = fixture_workspace();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, transport, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    select_environment(cx, "Alpha");
    let editor = open_request(cx, &workspace);

    send(&editor, cx);
    assert!(
        bar_shows(&editor, cx),
        "the send is held on the missing secret"
    );
    click(cx, "send-anyway".to_string());
    assert!(transport.requests().is_empty(), "nothing went out");
    assert!(
        shown(cx, set_button_selector(SECRET)),
        "the failed send's panel offers Set gh_api_key"
    );

    click(cx, set_button_selector(SECRET));
    set_in_globals_editor(&workspace, cx);
    assert!(
        shown(cx, RESEND_BUTTON_SELECTOR.to_string()),
        "the panel's re-check finds the value and offers Resend"
    );
    click(cx, RESEND_BUTTON_SELECTOR.to_string());
    assert!(
        carries_secret(&transport.requests()),
        "Resend carries the Global secret"
    );
    assert!(
        matches!(
            line_state(&editor, cx),
            EntryState::Resolved { secret: true, .. }
        ),
        "the line resolves the secret without a reopen"
    );
    assert!(!bar_shows(&editor, cx));
}

#[gpui::test]
fn test_a_global_secret_set_in_the_variables_editor_clears_the_bar_without_a_reopen(
    cx: &mut TestAppContext,
) {
    let fixture = fixture_workspace();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, transport, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    // No environment: the plain open edits the globals.
    let editor = open_request(cx, &workspace);
    send(&editor, cx);
    assert!(bar_shows(&editor, cx));

    cx.update(|window, cx| window.dispatch_action(OpenVariables.boxed_clone(), cx));
    cx.run_until_parked();
    draw_window(cx);
    set_in_globals_editor(&workspace, cx);

    assert_resolved_and_sent(&editor, &transport, &keychain, &fixture, cx);
}

#[gpui::test]
fn test_a_global_secret_stored_before_startup_resolves_once_the_folder_opens(
    cx: &mut TestAppContext,
) {
    let fixture = fixture_workspace();
    let keychain = Arc::new(MemorySecretStore::new());
    keychain
        .set(&global_secret_key(&fixture), &SecretValue::new(FAKE_SECRET))
        .expect("the earlier session's value is in the keychain");
    let (workspace, transport, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    select_environment(cx, "Alpha");
    let editor = open_request(cx, &workspace);

    assert_resolved_and_sent(&editor, &transport, &keychain, &fixture, cx);
}
