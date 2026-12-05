//! Defining a variable from where it is missing, in the running app: with no
//! environment active, a request uses `{{api_key}}` in its Bearer token and
//! `{{page_size}}` in its URL, neither defined anywhere. "Set it…" on the variable line
//! opens the variables editor on the globals with a row for that name already added —
//! a Secret for the credential, a Default otherwise — and the cursor in its value field
//! (the keychain field of a Secret, the local value of a Default). Saving lands each
//! value in its store (the keychain for the secret, `pustman.json` for a shared
//! default), and the variable line and the "Unresolved variables"
//! bar follow without reopening the tab. The Auth tab's "Use variable" → "New secret
//! variable…" ends with the Token field bound to the variable it created.
//!
//! The app boots through the real `pustman::init_with_store` over an in-memory store; the
//! OS keychain is replaced by a `MemorySecretStore` and the sends go to a
//! `FakeTransport` (the `wire_set_secret` shape). Every value is obviously fake.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, Body, Collection, HttpRequest, ItemId, Method, Request};
use environment_picker::env_editor::{EnvEditor, EnvEditorInputs, Save as SaveVariables};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{Action, AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use request_editor::RequestEditor;
use request_editor::send::set_http_client;
use request_editor::variable_line::EntryState;
use secrets::{MemorySecretStore, SecretKey, SecretStore};
use storage::LocalStore;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const FAKE_SECRET: &str = "token-REDACTED-example";
const REQUEST_NAME: &str = "List pets";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
}

fn save(root: &Path, item: Item) -> PathBuf {
    workspace_store::save_item(root, &item).expect("the fixture item is written")
}

/// A workspace with no globals and no environments, and one collection request that
/// uses two names nothing defines.
fn fixture(token: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Add variable workspace",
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
        url: "https://alpha.example.test/pets?limit={{page_size}}".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Bearer {
            token: Some(token.to_string()),
            extra: BTreeMap::new(),
        },
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    };
    let collection = Collection {
        id: ItemId::new(),
        name: "Pets".to_string(),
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
    }
}

/// Boot the app over an in-memory store with a memory keychain and a fake transport,
/// open the fixture folder and its request.
fn boot<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
    keychain: Arc<MemorySecretStore>,
) -> (
    Entity<Workspace>,
    Entity<RequestEditor>,
    &'a mut VisualTestContext,
) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store))));
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, b"ok".to_vec());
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
    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(REQUEST_NAME);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    let editor = cx
        .read(|cx| {
            workspace.read_with(cx, |workspace, cx| {
                workspace
                    .center_pane()
                    .read(cx)
                    .active_item()
                    .and_then(|item| item.to_any_view().downcast::<RequestEditor>().ok())
            })
        })
        .expect("the active tab is a request editor");
    (workspace, editor, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn env_editor(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Entity<EnvEditor>> {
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

fn line_state(editor: &Entity<RequestEditor>, cx: &VisualTestContext, name: &str) -> EntryState {
    cx.read(|cx| {
        editor
            .read(cx)
            .variable_line()
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.state.clone())
            .unwrap_or_else(|| panic!("{name} is on the variable line"))
    })
}

fn warned_names(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> Option<Vec<String>> {
    cx.read(|cx| {
        editor
            .read(cx)
            .unresolved_warning()
            .map(|warning| warning.names().to_vec())
    })
}

/// Save the open variables editor as its Save button does.
fn save_variables(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.dispatch_action(SaveVariables.boxed_clone(), cx));
    cx.run_until_parked();
    draw_window(cx);
}

/// The keychain key the globals' `name` lives under in the open workspace.
fn globals_key(cx: &VisualTestContext, name: &str) -> SecretKey {
    let workspace_id = cx.read(|cx| cx.global::<EnvEditorInputs>().workspace_id.clone());
    SecretKey::new(workspace_id, "globals", name).expect("the key is representable")
}

#[gpui::test]
fn wire_set_it_defines_an_undefined_secret_and_an_undefined_default(cx: &mut TestAppContext) {
    let fixture = fixture("{{api_key}}");
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, editor, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        warned_names(&editor, cx),
        Some(vec!["page_size".to_string(), "api_key".to_string()]),
        "the send is held on the two undefined names"
    );

    // The secret: Set it… opens the globals' editor with an api_key Secret row.
    click(cx, "variable-fix-api_key");
    let variables = env_editor(&workspace, cx).expect("Set it… opens the variables editor");
    let rows = cx.read(|cx| variables.read(cx).displayed_rows(cx));
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].key, "api_key",
        "the row is keyed by the missing name"
    );
    assert_eq!(
        rows[0].kind, "Secret",
        "a Bearer token's variable starts as a Secret"
    );
    let row_id = cx
        .read(|cx| variables.read(cx).row_ids())
        .first()
        .cloned()
        .expect("the added row");
    let secret_field = cx
        .read(|cx| variables.read(cx).row_fields(&row_id))
        .and_then(|fields| fields.secret)
        .expect("the Secret row's masked field");
    assert!(
        cx.update(|window, cx| secret_field.read(cx).focus_handle(cx).is_focused(window)),
        "the cursor is in the value field"
    );
    cx.simulate_input(FAKE_SECRET);
    save_variables(cx);
    assert!(
        env_editor(&workspace, cx).is_none(),
        "the save closes the editor"
    );
    assert_eq!(
        keychain
            .get(&globals_key(cx, "api_key"))
            .map(|value| value.expose().to_string())
            .ok()
            .as_deref(),
        Some(FAKE_SECRET),
        "the secret's value is in the keychain"
    );
    assert!(
        matches!(
            line_state(&editor, cx, "api_key"),
            EntryState::Resolved { secret: true, .. }
        ),
        "the variable line resolves the secret, masked"
    );

    // The default: Set it… opens a Default row with the cursor in its LOCAL value — a
    // credential the guess missed never lands in the committed file by default. The
    // shared value is typed there on purpose.
    click(cx, "variable-fix-page_size");
    let variables = env_editor(&workspace, cx).expect("Set it… opens the variables editor");
    let rows = cx.read(|cx| variables.read(cx).displayed_rows(cx));
    assert_eq!(rows.len(), 2, "the saved secret and the new row");
    assert_eq!(rows[1].key, "page_size");
    assert_eq!(rows[1].kind, "Default");
    let row_id = cx
        .read(|cx| variables.read(cx).row_ids())
        .get(1)
        .cloned()
        .expect("the added row");
    let fields = cx
        .read(|cx| variables.read(cx).row_fields(&row_id))
        .expect("the added row's fields");
    let local = fields.local.expect("a Default row has a local value");
    assert!(
        cx.update(|window, cx| local.read(cx).focus_handle(cx).is_focused(window)),
        "the cursor is in the local value field"
    );
    let shared = fields.shared.expect("a Default row has a shared value");
    cx.update(|_, cx| shared.update(cx, |field, cx| field.set_text("20", cx)));
    save_variables(cx);

    let document: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root.join("pustman.json")).expect("pustman.json reads"),
    )
    .expect("pustman.json parses");
    let globals = document["variables"]
        .as_array()
        .expect("the globals are written");
    assert_eq!(globals.len(), 2);
    assert_eq!(globals[0]["key"], "api_key");
    assert!(
        globals[0].get("value").is_none(),
        "a secret has no shared value"
    );
    assert_eq!(globals[1]["key"], "page_size");
    assert_eq!(
        globals[1]["value"], "20",
        "the default's value is in the file"
    );
    assert_eq!(
        line_state(&editor, cx, "page_size"),
        EntryState::Resolved {
            shown: "20".to_string(),
            source: "Source: Global".to_string(),
            secret: false,
        }
    );
    assert_eq!(
        warned_names(&editor, cx),
        None,
        "the Unresolved variables bar is gone without reopening the tab"
    );
}

#[gpui::test]
fn wire_new_secret_variable_binds_the_token_field_to_it(cx: &mut TestAppContext) {
    let fixture = fixture("");
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, editor, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    click(cx, "request-tab-auth");

    click(cx, "auth-use-variable-token");
    click(cx, "New secret variable…");
    let variables = env_editor(&workspace, cx).expect("the variables editor opens");
    let row_id = cx
        .read(|cx| variables.read(cx).row_ids())
        .first()
        .cloned()
        .expect("the added row");
    let fields = cx
        .read(|cx| variables.read(cx).row_fields(&row_id))
        .expect("the added row's fields");
    assert!(
        cx.update(|window, cx| fields.key.read(cx).focus_handle(cx).is_focused(window)),
        "the cursor is in the key field"
    );
    cx.simulate_input("my_token");
    let secret = fields.secret.expect("the new row is a Secret");
    cx.update(|_, cx| secret.update(cx, |field, cx| field.set_text(FAKE_SECRET, cx)));
    save_variables(cx);

    let token = cx.read(|cx| {
        editor
            .read(cx)
            .auth_tab()
            .read(cx)
            .bearer_token_input()
            .read(cx)
            .text()
    });
    assert_eq!(
        token, "{{my_token}}",
        "the field is bound to the new variable"
    );
    assert!(
        keychain.get(&globals_key(cx, "my_token")).is_ok(),
        "the new secret's value is in the keychain"
    );
}
