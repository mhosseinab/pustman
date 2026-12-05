//! gRPC tabs behave like the other protocols in the running app: a gRPC tab comes
//! back after a relaunch; `{{variables}}` in the target and a keychain secret in the
//! metadata resolve from the open workspace; a gRPC History row reopens its request; the
//! tab "+" menu offers gRPC; and a bare `host:port` that fails the TLS handshake says
//! that TLS is on and offers to retry without it, never falling back on its own.
//!
//! Every value is obviously fake.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{
    Auth, Collection, DescriptorSource, Environment, GrpcRequest, ItemId, KeyValue, Request,
    Variable, VariableKind,
};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::environment::SelectEnvironment;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use pustman_actions::workspace::NewGrpcRequest;
use request_editor::HistoryOrigin;
use request_editor::grpc_editor::{self, Descriptors, GrpcEditor};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::{HistoryEntry, LocalStore};
use ui::test_support::draw_window;
use workspace::{SAVE_DEBOUNCE, Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const FAKE_SECRET: &str = "token-REDACTED-example-s69x";
const REQUEST_NAME: &str = "Greeter call";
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

fn grpc_request(target: &str) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: REQUEST_NAME.to_string(),
        target: target.to_string(),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: vec![KeyValue {
            key: "x-token".to_string(),
            value: Some("{{token}}".to_string()),
            description: None,
            enabled: true,
            extra: BTreeMap::new(),
        }],
        auth: Auth::None,
        deadline_ms: None,
        tls: true,
        descriptor_source: DescriptorSource::default(),
        extra: BTreeMap::new(),
    }
}

/// A workspace with a "Dev" environment (`grpc_base`, the secret `token`) and a
/// collection holding one gRPC request to `{{grpc_base}}` sending `x-token: {{token}}`.
fn fixture(grpc_base: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let workspace_id = ItemId::new();
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "gRPC workspace",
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
            variable("grpc_base", Some(grpc_base), VariableKind::Default),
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
    let request = grpc_request("{{grpc_base}}");
    let request_id = request.id;
    let collection = Collection {
        id: ItemId::new(),
        name: "Services".to_string(),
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
            body: ItemBody::Request(Request::Grpc(request)),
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
    draw_window(cx);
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

fn active_grpc(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<GrpcEditor>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .and_then(|item| item.to_any_view().downcast::<GrpcEditor>().ok())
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

fn start_server(cx: &mut VisualTestContext) -> TestServer {
    let handle = cx.read(gpui_tokio::Tokio::handle);
    handle
        .block_on(TestServer::start(Reflection::V1))
        .expect("the gRPC test server starts")
}

fn descriptors(editor: &Entity<GrpcEditor>, cx: &VisualTestContext) -> Descriptors {
    cx.read(|cx| editor.read(cx).descriptors().clone())
}

#[gpui::test]
async fn grpc_target_resolves_variables(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let keychain = Arc::new(MemorySecretStore::new());
    let store = shared_store();
    let (workspace, cx) = boot(cx, &store, Arc::clone(&keychain));
    let server = start_server(cx);
    let folder = fixture(&server.url());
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
    let editor = active_grpc(&workspace, cx).expect("quick open opens the saved gRPC request");
    assert_eq!(cx.read(|cx| editor.read(cx).draft().id), folder.request_id);
    assert_eq!(
        cx.read(|cx| editor
            .read(cx)
            .binding()
            .installation_key()
            .map(str::to_owned)),
        Some(folder.workspace_key()),
        "the gRPC tab is bound to the folder it was opened from"
    );

    wait_until(cx, "reflection never resolved {{grpc_base}}", |cx| {
        matches!(descriptors(&editor, cx), Descriptors::Loaded)
    })
    .await;
    let index = cx
        .read(|cx| {
            editor.read(cx).methods().iter().position(|method| {
                method.service == "helloworld.Greeter" && method.method == "SayHello"
            })
        })
        .expect("reflection lists helloworld.Greeter/SayHello");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.choose_method(index, window, cx);
            editor.generate_example(cx);
            editor.invoke(cx);
        })
    });
    wait_until(cx, "the SayHello call never finished", |cx| {
        cx.read(|cx| !editor.read(cx).is_invoking())
    })
    .await;
    let (error, status) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.inline_error().map(|error| error.message.clone()),
            editor.last_response().map(|response| response.status.code),
        )
    });
    assert_eq!(
        error, None,
        "the keychain secret resolves: an unset one would stop the call"
    );
    assert_eq!(status, Some(0), "the resolved target answers OK");
}

#[gpui::test]
fn grpc_tab_restores_after_relaunch(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    const EDITED_TARGET: &str = "{{grpc_base}}/edited";
    let store = shared_store();
    let folder = fixture("http://grpc.example.test:50051");
    let keychain = Arc::new(MemorySecretStore::new());

    let (workspace, cx) = boot(cx, &store, keychain);
    open_folder(cx, &workspace, &folder);
    cx.dispatch_action(NewGrpcRequest);
    cx.run_until_parked();
    let editor = active_grpc(&workspace, cx).expect("a gRPC tab opened");
    cx.simulate_input(EDITED_TARGET);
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
    let rebuilt = active_grpc(&relaunched, cx).expect("the gRPC tab comes back after the relaunch");
    let (draft, restore_key) = cx.read(|cx| {
        let editor = rebuilt.read(cx);
        (
            editor.draft().clone(),
            editor.restore_binding().map(str::to_owned),
        )
    });
    assert_eq!(draft.id, saved_id, "the tab rebuilds under its own id");
    assert_eq!(draft.target, EDITED_TARGET, "the edited target comes back");
    assert_eq!(
        restore_key,
        Some(folder.workspace_key()),
        "the tab remembers the folder it was bound to"
    );
}

#[gpui::test]
fn grpc_history_row_reopens(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = boot(cx, &store, keychain);
    let folder = fixture("http://grpc.example.test:50051");
    open_folder(cx, &workspace, &folder);

    let recorded = GrpcRequest {
        service: "helloworld.Greeter".to_string(),
        method: "SayHello".to_string(),
        tls: false,
        deadline_ms: Some(1500),
        ..grpc_request("{{grpc_base}}")
    };
    let entry = HistoryEntry {
        id: None,
        workspace_id: "default".to_owned(),
        created_at: time::OffsetDateTime::now_utc(),
        protocol: grpc_editor::PROTOCOL.to_owned(),
        method: "POST".to_owned(),
        target: "grpc.example.test:50051".to_owned(),
        status: Some(0),
        duration_ms: Some(1),
        request_json: serde_json::to_value(grpc_editor::grpc_history_shape(&recorded))
            .expect("the shape serializes"),
        response_summary_json: None,
        response_body_prefix: None,
    };
    let origin = HistoryOrigin {
        installation_key: folder.workspace_key(),
        recorded_id: folder.request_id,
    };
    cx.update(|window, cx| {
        history_panel::open_entry::open_entry_recorded_in(
            &entry,
            Some(&origin.installation_key),
            &workspace,
            window,
            cx,
        )
    });
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_grpc(&workspace, cx).expect("the gRPC row reopens in a gRPC tab");
    cx.read(|cx| {
        let editor = editor.read(cx);
        let draft = editor.draft();
        assert_ne!(
            draft.id, recorded.id,
            "the reopened tab has its own identity"
        );
        assert_eq!(draft.target, recorded.target);
        assert_eq!(draft.service, recorded.service);
        assert_eq!(draft.method, recorded.method);
        assert!(!draft.tls, "the TLS switch comes back as it was");
        assert_eq!(draft.deadline_ms, Some(1500));
        assert_eq!(draft.metadata, recorded.metadata);
        assert!(editor.is_from_history());
        assert!(!editor.is_invoking(), "History never invokes on its own");
    });
}

#[gpui::test]
fn new_tab_menu_offers_grpc(cx: &mut TestAppContext) {
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = boot(cx, &store, keychain);
    // The tab strip, and the "+" in it, shows once the pane holds a tab.
    cx.dispatch_action(pustman_actions::workspace::NewTab);
    cx.run_until_parked();
    draw_window(cx);
    let plus = cx
        .debug_bounds("new-menu-button")
        .expect("the tab strip draws its + button");
    cx.simulate_click(plus.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    let entry = cx.debug_bounds("gRPC").expect("the menu lists gRPC");
    assert!(
        cx.debug_bounds("gRPC-hint").is_none(),
        "gRPC is not marked \"Not available yet\""
    );
    cx.simulate_click(entry.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        active_grpc(&workspace, cx).is_some(),
        "choosing gRPC opens a gRPC tab"
    );
}

#[gpui::test]
async fn tls_handshake_failure_explains_and_offers_plaintext(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = boot(cx, &store, keychain);
    let server = start_server(cx);
    cx.dispatch_action(NewGrpcRequest);
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_grpc(&workspace, cx).expect("a gRPC tab opened");
    // A bare host:port with the default TLS switch on, against a plaintext server.
    cx.simulate_input(&server.address().to_string());
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until(cx, "the TLS reflection load never failed", |cx| {
        matches!(descriptors(&editor, cx), Descriptors::Failed(_))
    })
    .await;
    draw_window(cx);
    let Descriptors::Failed(message) = descriptors(&editor, cx) else {
        unreachable!("waited for a failure");
    };
    assert!(
        message.contains("TLS is on"),
        "the error says TLS is on: {message}"
    );
    assert!(
        cx.read(|cx| editor.read(cx).offers_plaintext()),
        "the error offers Retry without TLS"
    );
    assert!(
        cx.read(|cx| editor.read(cx).draft().tls),
        "nothing falls back to plaintext on its own"
    );

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.retry_without_tls(cx)));
    wait_until(
        cx,
        "the plaintext retry never loaded the definitions",
        |cx| matches!(descriptors(&editor, cx), Descriptors::Loaded),
    )
    .await;
    assert!(!cx.read(|cx| editor.read(cx).draft().tls));
}
