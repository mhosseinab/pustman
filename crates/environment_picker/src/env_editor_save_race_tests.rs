//! A write that lands on the environment file while a save waits on the keychain is
//! caught by the second staleness check: the file keeps that write and the keychain gets
//! its old value back.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind, Workspace as WorkspaceModel};
use gpui::{Entity, KeyBinding, TestAppContext, VisualTestContext};
use secrets::{MemorySecretStore, SecretError, SecretKey, SecretStore, SecretValue};
use storage::LocalStore;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace_store::{Item, ItemBody};

use crate::env_editor::{EditTarget, EnvEditor, EnvEditorInputs, Open, Save, install_inputs};
use crate::secret_values::{SecretInputs, install_inputs as install_secret_inputs};

const WORKSPACE_ID: &str = "workspace-a";
const ENVIRONMENT_FILE: &str = "environments/staging.environment.json";
const VALUE_OLD: &str = "token-REDACTED-old";
const VALUE_NEW: &str = "token-REDACTED-new";
const TEAMMATE_WRITE: &str = "{\"written\": \"by a git pull while the save ran\"}";

/// A keychain whose first `set` also rewrites the environment file, as a `git pull`
/// landing while the OS keychain prompt is open would.
struct FileRewritingKeychain {
    inner: MemorySecretStore,
    environment_file: PathBuf,
    rewritten: Mutex<bool>,
}

impl SecretStore for FileRewritingKeychain {
    fn get(&self, key: &SecretKey) -> Result<SecretValue, SecretError> {
        self.inner.get(key)
    }

    fn set(&self, key: &SecretKey, value: &SecretValue) -> Result<(), SecretError> {
        let mut rewritten = self
            .rewritten
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !*rewritten {
            *rewritten = true;
            std::fs::write(&self.environment_file, TEAMMATE_WRITE)
                .expect("the concurrent write lands");
        }
        drop(rewritten);
        self.inner.set(key, value)
    }

    fn delete(&self, key: &SecretKey) -> Result<(), SecretError> {
        self.inner.delete(key)
    }
}

fn staging() -> Environment {
    Environment {
        id: ItemId::new(),
        name: "Staging".to_string(),
        variables: vec![Variable {
            key: "token".to_string(),
            value: None,
            kind: VariableKind::Secret,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
        extra: BTreeMap::new(),
    }
}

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
        root.join(ENVIRONMENT_FILE),
        serde_json::to_vec_pretty(environment).expect("the environment file serializes"),
    )
    .expect("the environment file is written");
}

fn inputs(root: &Path, environment: &Environment) -> EnvEditorInputs {
    let mut store = LocalStore::open(root.join("local.db")).expect("the local store opens");
    store.migrate().expect("the schema migrates");
    let item = Item {
        body: ItemBody::Environment(environment.clone()),
        dir: PathBuf::from("environments"),
        path: Some(PathBuf::from(ENVIRONMENT_FILE)),
    };
    EnvEditorInputs {
        workspace_id: WORKSPACE_ID.to_string(),
        workspace_root: root.to_path_buf(),
        target: EditTarget::new(item).expect("an environment is editable"),
        local_values: Vec::new(),
        store: Arc::new(Mutex::new(store)),
    }
}

fn editor_of(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Entity<EnvEditor>> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            crate::env_editor::test_lookup::active_editor(workspace, cx)
        })
    })
}

#[gpui::test]
fn test_a_file_write_during_the_keychain_step_refuses_the_save_and_restores_the_secret(
    cx: &mut TestAppContext,
) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let key = SecretKey::new(WORKSPACE_ID, environment.id.to_string(), "token")
        .expect("the fixture key is representable");
    let keychain = Arc::new(FileRewritingKeychain {
        inner: MemorySecretStore::new(),
        environment_file: root.path().join(ENVIRONMENT_FILE),
        rewritten: Mutex::new(false),
    });
    keychain
        .inner
        .set(&key, &SecretValue::new(VALUE_OLD))
        .expect("the fixture secret is seeded");

    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        install_secret_inputs(
            cx,
            SecretInputs {
                store: Arc::clone(&keychain) as Arc<dyn SecretStore>,
            },
        );
        cx.bind_keys([KeyBinding::new("ctrl-s", Save, Some("EnvEditor"))]);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    cx.update(|_window, cx| install_inputs(cx, inputs(root.path(), &environment)));
    cx.dispatch_action(Open);
    cx.run_until_parked();
    draw_window(cx);
    let editor = editor_of(&workspace, cx).expect("the editor opens");
    cx.run_until_parked();

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.set_secret_value("token", VALUE_NEW, cx));
        })
    });
    draw_window(cx);
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        editor_of(&workspace, cx).is_some(),
        "a refused save keeps the editor open on its rows"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join(ENVIRONMENT_FILE)).expect("the file reads"),
        TEAMMATE_WRITE,
        "the write that landed meanwhile is not overwritten"
    );
    assert_eq!(
        keychain
            .inner
            .get(&key)
            .expect("the secret is still stored")
            .expose(),
        VALUE_OLD,
        "the keychain value is put back"
    );
    let error = editor.read_with(cx, |editor, _| editor.error());
    assert!(
        error.is_some_and(|error| error.contains("changed on disk while saving")),
        "the refusal says why"
    );
}
