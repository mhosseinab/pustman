//! Untitled request tabs follow the open workspace's saved variables (human report
//! "although i have save the secret i still can not select it"): with a workspace open,
//! no environment selected and an untitled request tab on screen, a variable saved in
//! the globals through the variables editor's real save path reaches that tab at once —
//! its Auth tab's "Use variable" menu lists it, its variable line resolves it and its
//! send resolves it — for an HTTP and a GraphQL tab alike, without reopening the tab.
//!
//! The human's tab was one restored at launch: a draft comes back with no folder, so an
//! untitled tab — no snapshot holds it — came back bound to nothing and stayed so. The
//! restart tests run two launches over one local store and one keychain: the second
//! launch's restored tab is bound to its workspace again.
//!
//! The app boots through the real `pustman::init_with_store` over an in-memory store;
//! the OS keychain is replaced by a `MemorySecretStore` and the sends go to a
//! `FakeTransport` (the `wire_add_variable` shape). Every value is obviously fake.

#![allow(clippy::expect_used)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::ItemId;
use environment_picker::env_editor::{EnvEditor, Open as OpenEnvEditor, Save as SaveVariables};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{Action, AppContext, Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::workspace::{NewGraphQlRequest, NewRequest};
use request_editor::RequestEditor;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::send::set_http_client;
use request_editor::variable_line::EntryState;
use request_editor::variable_picker::VariableChoice;
use secrets::{MemorySecretStore, SecretStore};
use storage::LocalStore;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};

/// The obviously fake secret the save writes (`.agents/rules/tests.md`).
const FAKE_SECRET: &str = "token-REDACTED-example";

/// Where the untitled tab sends: a literal host, nothing from the workspace.
const TARGET: &str = "https://api.example.test/graphql";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
}

/// A workspace with no globals, no environments and no collections: the human's
/// `pustman_workspace` before its first variable.
fn empty_workspace() -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "pustman_workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    Fixture {
        _directory: directory,
        root,
    }
}

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

/// Boot the app over a fresh in-memory store with a memory keychain and a fake
/// transport, and open `fixture`'s folder.
fn boot<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
    keychain: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, FakeTransport, &'a mut VisualTestContext) {
    launch(cx, &shared_store(), fixture, keychain)
}

/// One launch of the app over `store`: its saved tabs come back, then `fixture`'s folder
/// opens.
fn launch<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
    fixture: &Fixture,
    keychain: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, FakeTransport, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(store))));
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

/// The active tab as `T`.
fn active_tab<T: 'static>(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<T> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<T>().ok())
        })
    })
    .expect("the active tab is of the expected kind")
}

/// An untitled HTTP tab, as New Request opens it, with `TARGET` typed in.
fn untitled_http_tab(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Entity<RequestEditor> {
    cx.dispatch_action(NewRequest);
    cx.run_until_parked();
    cx.simulate_input(TARGET);
    cx.run_until_parked();
    draw_window(cx);
    active_tab::<RequestEditor>(workspace, cx)
}

/// Save one globals variable through the variables editor's real save path: open it as
/// "Set it…" does (no environment is active, so it opens on the globals), fill the
/// added row's value and press Save.
fn save_global(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    name: &str,
    secret: bool,
    value: &str,
) {
    cx.dispatch_action(OpenEnvEditor {
        add: Some(name.to_string()),
        secret,
        ticket: None,
    });
    cx.run_until_parked();
    draw_window(cx);
    let variables = cx
        .read(|cx| {
            workspace.read_with(cx, |workspace, cx| {
                workspace
                    .center_pane()
                    .read(cx)
                    .active_item()
                    .and_then(|item| item.to_any_view().downcast::<EnvEditor>().ok())
            })
        })
        .expect("the variables editor opens");
    let row_id = cx
        .read(|cx| variables.read(cx).row_ids())
        .last()
        .cloned()
        .expect("the added row");
    let fields = cx
        .read(|cx| variables.read(cx).row_fields(&row_id))
        .expect("the added row's fields");
    let field = if secret { fields.secret } else { fields.shared }
        .expect("the added row has the value field its kind keeps");
    cx.update(|_, cx| field.update(cx, |field, cx| field.set_text(value, cx)));
    cx.update(|window, cx| window.dispatch_action(SaveVariables.boxed_clone(), cx));
    cx.run_until_parked();
    draw_window(cx);
}

/// What an Auth tab's "Use variable" menu lists: each name and whether it is a secret.
fn names(choices: Vec<VariableChoice>) -> Vec<(String, bool)> {
    choices
        .into_iter()
        .map(|choice| (choice.name, choice.secret))
        .collect()
}

/// What `editor`'s Auth tab offers.
fn http_choices(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> Vec<(String, bool)> {
    names(cx.read(|cx| editor.read(cx).auth_tab().read(cx).variable_choices()))
}

/// What `editor`'s Auth tab offers.
fn graphql_choices(editor: &Entity<GraphQlEditor>, cx: &VisualTestContext) -> Vec<(String, bool)> {
    names(cx.read(|cx| editor.read(cx).auth_tab().read(cx).variable_choices()))
}

/// The reproduction: the human's exact situation, a Secret global saved while an
/// untitled tab is open.
#[gpui::test]
fn wire_untitled_tab_lists_a_secret_global_saved_after_it_opened(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, _transport, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    let editor = untitled_http_tab(&workspace, cx);
    assert_eq!(
        http_choices(&editor, cx),
        Vec::new(),
        "nothing is defined yet"
    );

    save_global(&workspace, cx, "api_key", true, FAKE_SECRET);

    assert_eq!(
        http_choices(&editor, cx),
        vec![("api_key".to_string(), true)],
        "the saved secret global is offered, as a Secret"
    );
}

/// A Default global saved after the untitled tab opened is offered, shown on the
/// variable line and sent, without reopening the tab.
#[gpui::test]
fn wire_untitled_tab_resolves_a_default_global_saved_after_it_opened(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, transport, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    let editor = untitled_http_tab(&workspace, cx);
    cx.simulate_input("?page={{page_size}}");
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.read(|cx| editor.read(cx).variable_line().iter().any(|entry| {
            entry.name == "page_size" && !matches!(entry.state, EntryState::Resolved { .. })
        })),
        "before the save nothing defines page_size"
    );

    save_global(&workspace, cx, "page_size", false, "20");

    assert_eq!(
        http_choices(&editor, cx),
        vec![("page_size".to_string(), false)],
        "the saved default global is offered"
    );
    let state = cx.read(|cx| {
        editor
            .read(cx)
            .variable_line()
            .iter()
            .find(|entry| entry.name == "page_size")
            .map(|entry| entry.state.clone())
    });
    assert_eq!(
        state,
        Some(EntryState::Resolved {
            shown: "20".to_string(),
            source: "Source: Global".to_string(),
            secret: false,
        }),
        "the variable line resolves it without reopening the tab"
    );
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    let sent: Vec<String> = transport
        .requests()
        .iter()
        .map(|request| request.url.to_string())
        .collect();
    assert_eq!(
        sent,
        vec![format!("{TARGET}?page=20")],
        "the send resolves the saved global"
    );
}

/// A secret global whose keychain value was saved resolves at send from an untitled tab
/// that references it.
#[gpui::test]
fn wire_untitled_tab_sends_a_secret_global_saved_after_it_opened(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, transport, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    let editor = untitled_http_tab(&workspace, cx);
    cx.simulate_input("?key={{api_key}}");
    cx.run_until_parked();
    draw_window(cx);

    save_global(&workspace, cx, "api_key", true, FAKE_SECRET);

    assert!(
        cx.read(|cx| editor.read(cx).variable_line().iter().any(|entry| {
            entry.name == "api_key"
                && matches!(entry.state, EntryState::Resolved { secret: true, .. })
        })),
        "the variable line resolves the secret, masked"
    );
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    let sent: Vec<String> = transport
        .requests()
        .iter()
        .map(|request| request.url.to_string())
        .collect();
    assert_eq!(
        sent,
        vec![format!("{TARGET}?key={FAKE_SECRET}")],
        "the send resolves the secret from the keychain"
    );
}

/// An untitled GraphQL tab is offered a global saved after it opened.
#[gpui::test]
fn wire_untitled_graphql_tab_lists_a_global_saved_after_it_opened(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, _transport, cx) = boot(cx, &fixture, Arc::clone(&keychain));
    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    cx.simulate_input(TARGET);
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx);

    save_global(&workspace, cx, "api_key", true, FAKE_SECRET);
    save_global(&workspace, cx, "page_size", false, "20");

    assert_eq!(
        graphql_choices(&editor, cx),
        vec![
            ("api_key".to_string(), true),
            ("page_size".to_string(), false)
        ],
        "the GraphQL tab offers both saved globals"
    );
}

/// Let the autosave tick (2 s) save every open tab's draft.
fn autosave(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
}

/// The human's report end to end: an untitled tab bound to the workspace survives a
/// restart still bound to it — the secret global saved for it is offered, resolved on
/// the variable line and sent.
#[gpui::test]
fn wire_restored_untitled_tab_lists_and_sends_its_workspaces_secret_global(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let id = {
        let (workspace, _transport, cx) = launch(first, &store, &fixture, Arc::clone(&keychain));
        let editor = untitled_http_tab(&workspace, cx);
        cx.simulate_input("?key={{api_key}}");
        cx.run_until_parked();
        save_global(&workspace, cx, "api_key", true, FAKE_SECRET);
        autosave(cx);
        cx.read(|cx| editor.read(cx).draft().id)
    };

    let (workspace, transport, cx) = launch(second, &store, &fixture, Arc::clone(&keychain));
    draw_window(cx);
    let editor = active_tab::<RequestEditor>(&workspace, cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().id),
        id,
        "the restored untitled tab is the one on screen"
    );
    assert_eq!(
        http_choices(&editor, cx),
        vec![("api_key".to_string(), true)],
        "the restored tab offers the secret global, as a Secret"
    );
    assert!(
        cx.read(|cx| editor.read(cx).variable_line().iter().any(|entry| {
            entry.name == "api_key"
                && matches!(entry.state, EntryState::Resolved { secret: true, .. })
        })),
        "the variable line resolves it, masked"
    );
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    let sent: Vec<String> = transport
        .requests()
        .iter()
        .map(|request| request.url.to_string())
        .collect();
    assert_eq!(
        sent,
        vec![format!("{TARGET}?key={FAKE_SECRET}")],
        "the send resolves the secret from the keychain"
    );
}

/// A restored untitled tab sees a Default global saved after the restart, without
/// reopening it.
#[gpui::test]
fn wire_restored_untitled_tab_follows_a_default_global_saved_after_the_restart(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    {
        let (workspace, _transport, cx) = launch(first, &store, &fixture, Arc::clone(&keychain));
        untitled_http_tab(&workspace, cx);
        cx.simulate_input("?page={{page_size}}");
        cx.run_until_parked();
        autosave(cx);
    }

    let (workspace, _transport, cx) = launch(second, &store, &fixture, Arc::clone(&keychain));
    draw_window(cx);
    let editor = active_tab::<RequestEditor>(&workspace, cx);
    save_global(&workspace, cx, "page_size", false, "20");
    let state = cx.read(|cx| {
        editor
            .read(cx)
            .variable_line()
            .iter()
            .find(|entry| entry.name == "page_size")
            .map(|entry| entry.state.clone())
    });
    assert_eq!(
        state,
        Some(EntryState::Resolved {
            shown: "20".to_string(),
            source: "Source: Global".to_string(),
            secret: false,
        }),
        "the restored tab's variable line resolves the global saved after the restart"
    );
    assert_eq!(
        http_choices(&editor, cx),
        vec![("page_size".to_string(), false)]
    );
}

/// A restored untitled GraphQL tab is bound to its workspace again too.
#[gpui::test]
fn wire_restored_untitled_graphql_tab_lists_its_workspaces_globals(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    {
        let (workspace, _transport, cx) = launch(first, &store, &fixture, Arc::clone(&keychain));
        cx.dispatch_action(NewGraphQlRequest);
        cx.run_until_parked();
        cx.simulate_input(TARGET);
        cx.run_until_parked();
        save_global(&workspace, cx, "api_key", true, FAKE_SECRET);
        autosave(cx);
    }

    let (workspace, _transport, cx) = launch(second, &store, &fixture, Arc::clone(&keychain));
    draw_window(cx);
    let editor = active_tab::<GraphQlEditor>(&workspace, cx);
    assert_eq!(
        graphql_choices(&editor, cx),
        vec![("api_key".to_string(), true)],
        "the restored GraphQL tab offers the secret global"
    );
}

/// The binding names the folder, not just its id: a restored tab bound to one folder
/// gets nothing from another folder carrying the same `pustman.json`.
#[gpui::test]
fn wire_restored_tab_never_binds_to_another_folder_with_the_same_workspace_id(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let fixture = empty_workspace();
    let copy = empty_workspace();
    std::fs::copy(
        fixture.root.join("pustman.json"),
        copy.root.join("pustman.json"),
    )
    .expect("the copy carries the same workspace file");
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    {
        let (workspace, _transport, cx) = launch(first, &store, &fixture, Arc::clone(&keychain));
        untitled_http_tab(&workspace, cx);
        autosave(cx);
    }
    // The original folder is gone, so the launch reopen cannot bind the tab to it first:
    // the copy is the first folder the restored tab meets.
    drop(fixture);

    let (workspace, _transport, cx) = launch(second, &store, &copy, Arc::clone(&keychain));
    draw_window(cx);
    save_global(&workspace, cx, "api_key", true, FAKE_SECRET);
    let editor = active_tab::<RequestEditor>(&workspace, cx);
    assert_eq!(
        http_choices(&editor, cx),
        Vec::new(),
        "the copied folder's globals never reach a tab bound to the original"
    );
}
