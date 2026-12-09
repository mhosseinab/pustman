//! "Set it…" (`env_editor::Open` with `add`) for a name whose only row is disabled: the
//! open lands on that row, and the editor says why the name does not resolve.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind, Workspace as WorkspaceModel};
use gpui::{Entity, TestAppContext, VisualTestContext};
use storage::LocalStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace_store::{Item, ItemBody};

use super::{EditTarget, EnvEditorInputs, Open, install_inputs};

/// The workspace every fixture's rows belong to.
const WORKSPACE_ID: &str = "workspace-a";

/// One variable of the fixture environment.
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

/// The environment the tests edit, out of `variables`.
fn staging(variables: Vec<Variable>) -> Environment {
    Environment {
        id: ItemId::new(),
        name: "Staging".to_string(),
        variables,
        extra: BTreeMap::new(),
    }
}

/// The workspace item the environment's shared values are saved to.
fn environment_item(environment: &Environment) -> Item {
    Item {
        body: ItemBody::Environment(environment.clone()),
        dir: PathBuf::from("environments"),
        path: Some(PathBuf::from("environments/staging.environment.json")),
    }
}

/// A workspace folder holding `pustman.json` and the fixture environment's file.
fn workspace_with(root: &Path, environment: &Environment) {
    let workspace_file = WorkspaceModel {
        id: ItemId::new(),
        name: "Fixture workspace".to_string(),
        format_version: "1.0".to_string(),
        extra: BTreeMap::new(),
    };
    std::fs::create_dir_all(root.join("environments")).expect("the environments folder is created");
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_vec_pretty(&workspace_file).expect("the workspace file serializes"),
    )
    .expect("pustman.json is written");
    std::fs::write(
        root.join("environments/staging.environment.json"),
        serde_json::to_vec_pretty(environment).expect("the environment file serializes"),
    )
    .expect("the environment file is written");
}

/// The local store the editor saves local values into.
fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

/// The inputs one open round runs with: `environment`'s scope over `root`.
fn inputs(root: &Path, store: Arc<Mutex<LocalStore>>, environment: Environment) -> EnvEditorInputs {
    let target =
        EditTarget::new(environment_item(&environment)).expect("an environment is editable");
    EnvEditorInputs {
        workspace_id: WORKSPACE_ID.to_string(),
        workspace_root: root.to_path_buf(),
        target,
        local_values: Vec::new(),
        store,
    }
}

/// A workspace window with this crate wired up, drawn and active.
fn editor_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    (workspace, cx)
}

/// Dispatch "Set it…"'s open for `name` over a Staging scope holding `variables`.
fn set_it<'a>(
    name: &str,
    variables: Vec<Variable>,
    cx: &'a mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<Workspace>,
    &'a mut VisualTestContext,
) {
    let root = tempfile::tempdir().expect("the fixture workspace has a folder");
    let environment = staging(variables);
    workspace_with(root.path(), &environment);
    let (workspace, cx) = editor_window(cx);
    cx.update(|_window, cx| install_inputs(cx, inputs(root.path(), open_store(), environment)));
    cx.dispatch_action(Open {
        add: Some(name.to_string()),
        secret: true,
        ticket: None,
    });
    cx.run_until_parked();
    draw_window(cx);
    (root, workspace, cx)
}

const DISABLED_WARNING: &str = "Disabled in Staging: enable it to send it.";

#[gpui::test]
fn test_set_it_on_a_name_only_a_disabled_row_carries_says_the_row_is_disabled(
    cx: &mut TestAppContext,
) {
    let mut token = variable("token", None, VariableKind::Secret);
    token.enabled = false;
    let (_root, _workspace, cx) = set_it("token", vec![token], cx);

    assert!(
        cx.debug_bounds(toast_message_selector(DISABLED_WARNING).leak())
            .is_some(),
        "the warning names the scope the row is disabled in"
    );
}

#[gpui::test]
fn test_set_it_on_a_new_name_shows_no_warning(cx: &mut TestAppContext) {
    let (_root, workspace, cx) = set_it("token", Vec::new(), cx);

    let toasts =
        cx.read(|cx| workspace.read_with(cx, |workspace, _| workspace.toasts().read(cx).len()));
    assert_eq!(toasts, 0, "a new row is not a disabled one");
}
