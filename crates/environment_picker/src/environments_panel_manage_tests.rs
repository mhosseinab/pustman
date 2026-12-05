//! Rename and delete an environment from the sidebar: a rename writes the file and
//! keeps the active choice, an empty or taken name is refused inline, a delete removes
//! the file and only this environment's local values and keychain entries, Cancel removes
//! nothing, and a read-only workspace offers both only as disabled entries.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::{LocalStore, LocalValue};
use ui::test_support::{draw_window, init_test};
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

use super::manage::{
    DELETE_CANCEL_ID, DELETE_CONFIRM_ID, DELETE_ENTRY, EMPTY_NAME_MESSAGE, RENAME_ENTRY,
    duplicate_name_message,
};
use super::{EnvironmentsPanel, PANEL_ID, row_id};
use crate::secret_values::{self, SecretInputs};
use crate::selector::{SelectorInputs, install_inputs};

const WORKSPACE_KEY: &str = "workspace-key";

fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn workspace_folder(parent: &Path, format_version: &str) -> PathBuf {
    let root = parent.join("commerce");
    std::fs::create_dir_all(&root).expect("the workspace folder is created");
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Commerce",
        "format_version": format_version,
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("pustman.json is written");
    root
}

fn variable(key: &str, kind: VariableKind) -> Variable {
    Variable {
        key: key.to_owned(),
        value: (kind == VariableKind::Default).then(|| "shared".to_owned()),
        kind,
        enabled: true,
        description: None,
        extra: Default::default(),
    }
}

fn environment(name: &str) -> Environment {
    Environment {
        id: ItemId::new(),
        name: name.to_owned(),
        variables: vec![
            variable("base", VariableKind::Default),
            variable("token", VariableKind::Secret),
        ],
        extra: Default::default(),
    }
}

/// Write `environment` into `root` the way the app does.
fn write_environment(root: &Path, environment: &Environment) {
    workspace_store::save_item(
        root,
        &Item {
            body: ItemBody::Environment(environment.clone()),
            dir: PathBuf::from("environments"),
            path: None,
        },
    )
    .expect("the environment is written");
}

fn environment_files(root: &Path) -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir(root.join("environments"))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

struct Fixture<'a> {
    panel: Entity<EnvironmentsPanel>,
    workspace: Entity<Workspace>,
    store: Arc<Mutex<LocalStore>>,
    cx: &'a mut VisualTestContext,
}

/// A window showing the Environments view over `root`, listing `environments` with
/// `active` active.
fn open_panel<'a>(
    root: &Path,
    environments: Vec<Environment>,
    active: Option<ItemId>,
    cx: &'a mut TestAppContext,
) -> Fixture<'a> {
    cx.update(init_test);
    cx.update(workspace::init);
    cx.update(super::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let panel = cx.update(|_window, cx| {
        let weak = workspace.downgrade();
        cx.new(|cx| EnvironmentsPanel::new(weak, cx))
    });
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
            workspace
                .left_dock()
                .update(cx, |dock, cx| dock.activate_panel(PANEL_ID, window, cx));
        });
    });
    let folder = root.to_path_buf();
    cx.update(|_window, cx| {
        let opener = WorkspaceOpen::for_window(workspace.entity_id(), cx)
            .expect("workspace::init attaches an opener");
        opener.update(cx, |opener, cx| opener.open_folder(folder, cx));
    });
    cx.run_until_parked();
    let store = open_store();
    cx.update(|_window, cx| {
        install_inputs(
            cx,
            SelectorInputs {
                workspace_id: WORKSPACE_KEY.to_owned(),
                environments,
                active,
                store: Arc::clone(&store),
            },
        );
    });
    cx.run_until_parked();
    draw_window(cx);
    Fixture {
        panel,
        workspace,
        store,
        cx,
    }
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let bounds = cx
        .debug_bounds(selector.to_owned().leak())
        .unwrap_or_else(|| panic!("{selector} renders"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn right_click(cx: &mut VisualTestContext, selector: &str) {
    let bounds = cx
        .debug_bounds(selector.to_owned().leak())
        .unwrap_or_else(|| panic!("{selector} renders"));
    cx.simulate_mouse_down(bounds.center(), gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(bounds.center(), gpui::MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

/// Type `name` into the open rename field and press Enter.
fn submit_rename(fixture: &mut Fixture, name: &str) {
    let panel = fixture.panel.clone();
    fixture.cx.update(|_window, cx| {
        let input = panel
            .read(cx)
            .renaming
            .as_ref()
            .map(|state| state.input.clone())
            .expect("a rename field is open");
        input.update(cx, |input, cx| input.set_text(name, cx));
    });
    // The typing's Changed lands first, as it does when a user types before Enter.
    fixture.cx.run_until_parked();
    fixture.cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.commit_rename(name.to_owned(), window, cx)
        });
    });
    fixture.cx.run_until_parked();
    draw_window(fixture.cx);
}

fn rename_error(fixture: &mut Fixture) -> Option<String> {
    let panel = fixture.panel.clone();
    fixture.cx.update(|_window, cx| {
        panel
            .read(cx)
            .renaming
            .as_ref()
            .and_then(|state| state.error.as_ref().map(ToString::to_string))
    })
}

#[gpui::test]
fn test_rename_from_the_row_menu_writes_the_file_and_keeps_the_environment_active(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let root = workspace_folder(directory.path(), workspace_store::FORMAT_VERSION);
    let staging = environment("Staging");
    let id = staging.id;
    write_environment(&root, &staging);
    let mut fixture = open_panel(&root, vec![staging], Some(id), cx);

    right_click(fixture.cx, &row_id(id));
    click(fixture.cx, RENAME_ENTRY);
    submit_rename(&mut fixture, "Production");

    assert_eq!(
        environment_files(&root),
        vec!["production.environment.json".to_owned()],
        "the file follows the new name and the old one is gone"
    );
    let written: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("environments/production.environment.json"))
            .expect("the renamed file reads"),
    )
    .expect("the renamed file is JSON");
    assert_eq!(written["name"], "Production");
    assert_eq!(written["id"], id.to_string(), "the id inside never changes");
    let (active, name) = fixture.cx.update(|_window, cx| {
        let inputs = cx.global::<SelectorInputs>();
        (inputs.active, inputs.environments[0].name.clone())
    });
    assert_eq!(active, Some(id), "the renamed environment stays active");
    assert_eq!(name, "Production", "the list shows the new name");
    let workspace = fixture.workspace.clone();
    let snapshot_name = fixture.cx.update(|_window, cx| {
        let opener = WorkspaceOpen::for_window(workspace.entity_id(), cx).expect("an opener");
        opener
            .read(cx)
            .snapshot()
            .and_then(|snapshot| snapshot.items.get(&id).map(Item::name))
    });
    assert_eq!(
        snapshot_name.as_deref(),
        Some("Production"),
        "the workspace is re-read, so every open tab's scopes take the new name"
    );
}

#[gpui::test]
fn test_f2_on_a_focused_row_opens_the_inline_rename(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let root = workspace_folder(directory.path(), workspace_store::FORMAT_VERSION);
    let staging = environment("Staging");
    let id = staging.id;
    write_environment(&root, &staging);
    let fixture = open_panel(&root, vec![staging], None, cx);

    click(fixture.cx, &row_id(id));
    fixture.cx.simulate_keystrokes("f2");
    fixture.cx.run_until_parked();
    let panel = fixture.panel.clone();
    let renaming = fixture
        .cx
        .update(|_window, cx| panel.read(cx).renaming.as_ref().map(|state| state.id));
    assert_eq!(
        renaming,
        Some(id),
        "F2 turns the focused row into a rename field"
    );
}

#[gpui::test]
fn test_rename_refuses_an_empty_name_and_a_taken_one_inline(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let root = workspace_folder(directory.path(), workspace_store::FORMAT_VERSION);
    let (staging, production) = (environment("Staging"), environment("Production"));
    let id = staging.id;
    write_environment(&root, &staging);
    write_environment(&root, &production);
    let mut fixture = open_panel(&root, vec![production, staging], None, cx);
    let before = environment_files(&root);

    let panel = fixture.panel.clone();
    fixture
        .cx
        .update(|window, cx| panel.update(cx, |panel, cx| panel.begin_rename(id, window, cx)));
    fixture.cx.run_until_parked();
    draw_window(fixture.cx);

    submit_rename(&mut fixture, "   ");
    assert_eq!(
        rename_error(&mut fixture).as_deref(),
        Some(EMPTY_NAME_MESSAGE)
    );
    assert!(
        fixture
            .cx
            .debug_bounds(format!("{}-rename-error", row_id(id)).leak())
            .is_some(),
        "the refusal is drawn under the field"
    );

    submit_rename(&mut fixture, "production");
    assert_eq!(
        rename_error(&mut fixture),
        Some(duplicate_name_message("production")),
        "a name another environment has, in any case, is refused"
    );
    assert_eq!(environment_files(&root), before, "nothing was written");
}

/// Seed this environment's local value and secret, and same-named bystanders in another
/// scope and another workspace.
fn seed_values(
    store: &Arc<Mutex<LocalStore>>,
    secrets: &Arc<dyn SecretStore>,
    scope_id: &str,
    other_scope: &str,
) {
    let store = store.lock().expect("the store locks");
    for (workspace_id, scope) in [
        (WORKSPACE_KEY, scope_id),
        (WORKSPACE_KEY, other_scope),
        ("another-workspace", scope_id),
    ] {
        store
            .local_values()
            .insert(&LocalValue {
                workspace_id: workspace_id.to_owned(),
                scope_id: scope.to_owned(),
                key: "base".to_owned(),
                value: "local".to_owned(),
            })
            .expect("a local value is stored");
        secrets
            .set(
                &SecretKey::new(workspace_id, scope, "token").expect("a valid key"),
                &SecretValue::new("s3cret"),
            )
            .expect("a secret is stored");
    }
}

fn secret_exists(secrets: &Arc<dyn SecretStore>, workspace_id: &str, scope: &str) -> bool {
    secrets
        .get(&SecretKey::new(workspace_id, scope, "token").expect("a valid key"))
        .is_ok()
}

fn local_scopes(store: &Arc<Mutex<LocalStore>>, workspace_id: &str) -> Vec<String> {
    store
        .lock()
        .expect("the store locks")
        .local_values()
        .list(workspace_id)
        .expect("the local values list")
        .into_iter()
        .map(|value| value.scope_id)
        .collect()
}

#[gpui::test]
fn test_deleting_the_active_environment_removes_its_file_values_and_secrets_only(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let root = workspace_folder(directory.path(), workspace_store::FORMAT_VERSION);
    let (staging, production) = (environment("Staging"), environment("Production"));
    let (id, other_id) = (staging.id, production.id);
    write_environment(&root, &staging);
    write_environment(&root, &production);
    let fixture = open_panel(&root, vec![production, staging], Some(id), cx);
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    fixture.cx.update(|_window, cx| {
        secret_values::install_inputs(
            cx,
            SecretInputs {
                store: Arc::clone(&secrets),
            },
        );
    });
    let (scope, other_scope) = (id.to_string(), other_id.to_string());
    seed_values(&fixture.store, &secrets, &scope, &other_scope);

    right_click(fixture.cx, &row_id(id));
    click(fixture.cx, DELETE_ENTRY);
    click(fixture.cx, DELETE_CONFIRM_ID);

    assert_eq!(
        environment_files(&root),
        vec!["production.environment.json".to_owned()],
        "the deleted environment's file is gone; the other stays"
    );
    assert_eq!(
        local_scopes(&fixture.store, WORKSPACE_KEY),
        vec![other_scope.clone()],
        "only this environment's local values go"
    );
    assert_eq!(
        local_scopes(&fixture.store, "another-workspace"),
        vec![scope.clone()],
        "another workspace's values under the same scope id stay"
    );
    assert!(
        !secret_exists(&secrets, WORKSPACE_KEY, &scope),
        "its secret goes"
    );
    assert!(
        secret_exists(&secrets, WORKSPACE_KEY, &other_scope),
        "a same-named secret in another environment stays"
    );
    assert!(
        secret_exists(&secrets, "another-workspace", &scope),
        "a same-named secret in another workspace stays"
    );
    let (active, listed) = fixture.cx.update(|_window, cx| {
        let inputs = cx.global::<SelectorInputs>();
        (
            inputs.active,
            inputs
                .environments
                .iter()
                .map(|environment| environment.id)
                .collect::<Vec<_>>(),
        )
    });
    assert_eq!(
        active, None,
        "deleting the active environment leaves No environment"
    );
    assert_eq!(listed, vec![other_id], "the list drops it");
}

#[gpui::test]
fn test_cancelling_the_delete_confirm_removes_nothing(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let root = workspace_folder(directory.path(), workspace_store::FORMAT_VERSION);
    let staging = environment("Staging");
    let id = staging.id;
    write_environment(&root, &staging);
    let fixture = open_panel(&root, vec![staging], Some(id), cx);
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    fixture.cx.update(|_window, cx| {
        secret_values::install_inputs(
            cx,
            SecretInputs {
                store: Arc::clone(&secrets),
            },
        );
    });
    let scope = id.to_string();
    seed_values(&fixture.store, &secrets, &scope, "other");

    click(fixture.cx, &row_id(id));
    fixture.cx.simulate_keystrokes("delete");
    fixture.cx.run_until_parked();
    draw_window(fixture.cx);
    click(fixture.cx, DELETE_CANCEL_ID);

    assert!(
        fixture.cx.debug_bounds(DELETE_CONFIRM_ID).is_none(),
        "Cancel closes the confirm"
    );
    assert_eq!(
        environment_files(&root),
        vec!["staging.environment.json".to_owned()]
    );
    assert!(local_scopes(&fixture.store, WORKSPACE_KEY).contains(&scope));
    assert!(secret_exists(&secrets, WORKSPACE_KEY, &scope));
    let active = fixture
        .cx
        .update(|_window, cx| cx.global::<SelectorInputs>().active);
    assert_eq!(active, Some(id), "the active choice is untouched");
}

#[gpui::test]
fn test_a_read_only_workspace_offers_rename_and_delete_only_disabled(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let staging = environment("Staging");
    let id = staging.id;
    // Written while writable, then the folder declares a newer major version.
    let root = workspace_folder(directory.path(), workspace_store::FORMAT_VERSION);
    write_environment(&root, &staging);
    let root = workspace_folder(directory.path(), "2.0");
    let fixture = open_panel(&root, vec![staging], None, cx);
    assert!(fixture.cx.read(workspace::read_only::is_read_only));

    right_click(fixture.cx, &row_id(id));
    for entry in [RENAME_ENTRY, DELETE_ENTRY] {
        assert!(
            fixture
                .cx
                .debug_bounds(format!("{entry}-hint").leak())
                .is_some(),
            "{entry} is listed with its reason"
        );
    }
    click(fixture.cx, RENAME_ENTRY);
    click(fixture.cx, DELETE_ENTRY);
    let panel = fixture.panel.clone();
    let renaming = fixture
        .cx
        .update(|_window, cx| panel.read(cx).renaming.is_some());
    assert!(!renaming, "a disabled Rename does nothing");
    assert!(
        fixture.cx.debug_bounds(DELETE_CONFIRM_ID).is_none(),
        "a disabled Delete asks nothing"
    );
    assert_eq!(
        environment_files(&root),
        vec!["staging.environment.json".to_owned()]
    );
}
