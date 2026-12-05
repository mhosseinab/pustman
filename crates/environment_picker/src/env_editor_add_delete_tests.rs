//! Adding and deleting variables in the variables editor: "Add variable" appends
//! an empty row with the cursor in its key field, each row's delete button removes it,
//! and the one save path writes what the editor shows — a deleted secret takes the
//! keychain entry the editor knows about with it, and an empty or duplicate key is
//! refused before anything is written. `env_editor::Open { add, .. }` opens with a row
//! for a name already added and answers its ticket once the save lands. Every value
//! here is obviously fake; the keychain is a `secrets::MemorySecretStore`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind};
use gpui::{Entity, Focusable, KeyBinding, TestAppContext, VisualTestContext};
use pustman_actions::variables::VariableCreated;
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::{LocalStore, LocalValue};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace_store::{Item, ItemBody};

use super::{
    DUPLICATE_KEY_PREFIX, EditTarget, EnvEditor, EnvEditorInputs, KEY_REQUIRED_MESSAGE, Open, Save,
    install_inputs,
};
use crate::secret_values::{self, SecretInputs};

const WORKSPACE_ID: &str = "workspace-a";
const ENVIRONMENT_FILE: &str = "environments/staging.environment.json";
const FAKE_SECRET: &str = "secret-REDACTED-example";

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

fn staging(variables: Vec<Variable>) -> Environment {
    Environment {
        id: ItemId::new(),
        name: "Staging".to_string(),
        variables,
        extra: BTreeMap::new(),
    }
}

fn workspace_with(root: &Path, environment: &Environment) {
    let workspace_file = api_model::Workspace {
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

fn open_store(path: &Path) -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open(path).expect("the local store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn inputs(root: &Path, environment: &Environment) -> EnvEditorInputs {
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
        store: open_store(&root.join("local.db")),
    }
}

fn editor_window(
    cx: &mut TestAppContext,
    secret_store: Arc<dyn SecretStore>,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        secret_values::install_inputs(
            cx,
            SecretInputs {
                store: secret_store,
            },
        );
        cx.bind_keys([KeyBinding::new("ctrl-s", Save, Some("EnvEditor"))]);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    (workspace, cx)
}

fn open_editor(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    inputs: EnvEditorInputs,
    action: Open,
) -> Entity<EnvEditor> {
    cx.update(|_window, cx| install_inputs(cx, inputs));
    cx.dispatch_action(action);
    cx.run_until_parked();
    draw_window(cx);
    let editor = cx
        .read(|cx| {
            workspace.read_with(cx, |workspace, cx| {
                crate::env_editor::test_lookup::active_editor(workspace, cx)
            })
        })
        .expect("dispatching env_editor::Open opens the editor");
    cx.run_until_parked();
    editor
}

fn save(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    draw_window(cx);
}

fn file_variables(root: &Path) -> Vec<Variable> {
    let bytes = std::fs::read(root.join(ENVIRONMENT_FILE)).expect("the environment file reads");
    let environment: Environment =
        serde_json::from_slice(&bytes).expect("the environment file parses");
    environment.variables
}

fn secret_key(environment: &Environment, variable_key: &str) -> SecretKey {
    SecretKey::new(WORKSPACE_ID, environment.id.to_string(), variable_key)
        .expect("the fixture key is representable in the keychain")
}

fn stored(store: &dyn SecretStore, environment: &Environment, key: &str) -> Option<String> {
    store
        .get(&secret_key(environment, key))
        .ok()
        .map(|value| value.expose().to_string())
}

/// Type `text` into one of a row's fields, as keystrokes would.
fn type_into(
    cx: &mut VisualTestContext,
    field: &Entity<text_input::TextInput>,
    text: &'static str,
) {
    cx.update(|_, cx| field.update(cx, |field, cx| field.set_text(text, cx)));
}

#[gpui::test]
fn test_adding_and_deleting_rows_saves_exactly_the_rows_the_editor_shows(cx: &mut TestAppContext) {
    let environment = staging(vec![
        variable(
            "base_url",
            Some("https://api.example.test"),
            VariableKind::Default,
        ),
        variable("page_size", Some("20"), VariableKind::Default),
    ]);
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    // page_size's local value, which deleting the row must clear.
    open_store(&root.path().join("local.db"))
        .lock()
        .expect("the store lock is healthy")
        .local_values()
        .insert(&LocalValue {
            workspace_id: WORKSPACE_ID.to_string(),
            scope_id: environment.id.to_string(),
            key: "page_size".to_string(),
            value: "50".to_string(),
        })
        .expect("the local value is seeded");
    let keychain: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = editor_window(cx, keychain);
    let editor = open_editor(cx, &workspace, inputs(root.path(), &environment), Open);

    // Delete page_size, add a row and delete it again, add the row that stays.
    let ids = cx.read(|cx| editor.read(cx).row_ids());
    let page_size = ids.get(1).cloned().expect("two rows loaded");
    let (discarded, kept) = cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.delete_row(&page_size, window, cx);
            let discarded = editor.add_variable(window, cx).expect("a row is added");
            let kept = editor.add_variable(window, cx).expect("a row is added");
            (discarded, kept)
        })
    });
    assert_ne!(discarded, kept, "added rows never share an id");
    assert!(
        !ids.contains(&kept),
        "an added row's id never collides with a loaded row's"
    );
    let key_focused = cx.update(|window, cx| {
        let fields = editor
            .read(cx)
            .row_fields(&kept)
            .expect("the kept row exists");
        fields.key.read(cx).focus_handle(cx).is_focused(window)
    });
    assert!(
        key_focused,
        "Add variable puts the cursor in the new key field"
    );
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.delete_row(&discarded, window, cx))
    });
    let fields = cx
        .read(|cx| editor.read(cx).row_fields(&kept))
        .expect("the kept row survives deleting another");
    type_into(cx, &fields.key, "region");
    type_into(
        cx,
        fields.shared.as_ref().expect("a Default row"),
        "eu-west-1",
    );
    draw_window(cx);
    save(cx);

    assert!(
        cx.read(|cx| editor.read(cx).error()).is_none(),
        "the save is not refused"
    );
    assert_eq!(
        file_variables(root.path()),
        vec![
            variable(
                "base_url",
                Some("https://api.example.test"),
                VariableKind::Default
            ),
            variable("region", Some("eu-west-1"), VariableKind::Default),
        ],
        "the file holds the kept row and the added one, in display order"
    );
    let fresh = LocalStore::open(root.path().join("local.db")).expect("the store reopens");
    assert!(
        fresh
            .local_values()
            .list(WORKSPACE_ID)
            .expect("the local values read")
            .iter()
            .all(|value| value.key != "page_size"),
        "the deleted row's local value is cleared"
    );
}

#[gpui::test]
fn test_deleting_a_secret_row_removes_its_keychain_entry(cx: &mut TestAppContext) {
    let environment = staging(vec![
        variable(
            "base_url",
            Some("https://api.example.test"),
            VariableKind::Default,
        ),
        variable("api_key", None, VariableKind::Secret),
    ]);
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let memory = Arc::new(MemorySecretStore::new());
    memory
        .set(
            &secret_key(&environment, "api_key"),
            &SecretValue::new(FAKE_SECRET),
        )
        .expect("the fixture secret is seeded");
    // The same name under another scope and under another workspace: not this editor's
    // entries, so a delete must leave both alone.
    let other_scope = SecretKey::new(WORKSPACE_ID, ItemId::new().to_string(), "api_key")
        .expect("the key is representable");
    let other_workspace = SecretKey::new("workspace-b", environment.id.to_string(), "api_key")
        .expect("the key is representable");
    for key in [&other_scope, &other_workspace] {
        memory
            .set(key, &SecretValue::new(FAKE_SECRET))
            .expect("the bystander secret is seeded");
    }
    let keychain: Arc<dyn SecretStore> = memory.clone();
    let (workspace, cx) = editor_window(cx, keychain);
    let editor = open_editor(cx, &workspace, inputs(root.path(), &environment), Open);

    let secret_row = cx
        .read(|cx| editor.read(cx).row_ids())
        .get(1)
        .cloned()
        .expect("the secret row loaded");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.delete_row(&secret_row, window, cx))
    });
    save(cx);

    assert_eq!(
        stored(memory.as_ref(), &environment, "api_key"),
        None,
        "the deleted secret's keychain entry is gone"
    );
    for key in [&other_scope, &other_workspace] {
        assert!(
            memory.get(key).is_ok(),
            "an entry of another scope or workspace survives the delete"
        );
    }
    assert_eq!(
        file_variables(root.path()),
        vec![variable(
            "base_url",
            Some("https://api.example.test"),
            VariableKind::Default
        )],
    );
}

#[gpui::test]
fn test_an_empty_or_duplicate_key_is_refused_and_nothing_is_written(cx: &mut TestAppContext) {
    let environment = staging(vec![variable(
        "base_url",
        Some("https://api.example.test"),
        VariableKind::Default,
    )]);
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let before = std::fs::read(root.path().join(ENVIRONMENT_FILE)).expect("the file reads");
    let memory = Arc::new(MemorySecretStore::new());
    let keychain: Arc<dyn SecretStore> = memory.clone();
    let (workspace, cx) = editor_window(cx, keychain);
    let editor = open_editor(cx, &workspace, inputs(root.path(), &environment), Open);

    // An added Secret row with a value but no key.
    let added = cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let added = editor.add_variable(window, cx).expect("a row is added");
            editor.set_row_secret(&added, true, window, cx);
            added
        })
    });
    let fields = cx
        .read(|cx| editor.read(cx).row_fields(&added))
        .expect("the added row exists");
    type_into(
        cx,
        fields.secret.as_ref().expect("a Secret row"),
        FAKE_SECRET,
    );
    save(cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).error()).as_deref(),
        Some(KEY_REQUIRED_MESSAGE),
        "an empty key is refused inline"
    );

    type_into(cx, &fields.key, "base_url");
    save(cx);
    let error = cx
        .read(|cx| editor.read(cx).error())
        .expect("a duplicate key is refused inline");
    assert!(error.starts_with(DUPLICATE_KEY_PREFIX), "{error}");

    assert_eq!(
        std::fs::read(root.path().join(ENVIRONMENT_FILE)).expect("the file reads"),
        before,
        "the file is untouched"
    );
    assert_eq!(
        stored(memory.as_ref(), &environment, "base_url"),
        None,
        "nothing reached the keychain"
    );
}

#[gpui::test]
fn test_open_with_a_name_adds_its_row_and_answers_the_ticket_once_saved(cx: &mut TestAppContext) {
    let environment = staging(Vec::new());
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let memory = Arc::new(MemorySecretStore::new());
    let keychain: Arc<dyn SecretStore> = memory.clone();
    let (workspace, cx) = editor_window(cx, keychain);
    let answers = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        let answers = answers.clone();
        cx.on_action(move |created: &VariableCreated, _cx| {
            answers.borrow_mut().push(created.clone())
        });
    });
    let editor = open_editor(
        cx,
        &workspace,
        inputs(root.path(), &environment),
        Open {
            add: Some("api_key".to_string()),
            secret: true,
            ticket: Some(7),
        },
    );

    let rows = cx.read(|cx| editor.read(cx).displayed_rows(cx));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, "api_key", "the row is keyed by the name");
    assert_eq!(rows[0].kind, "Secret");
    let row_id = cx
        .read(|cx| editor.read(cx).row_ids())
        .first()
        .cloned()
        .expect("the added row");
    let fields = cx
        .read(|cx| editor.read(cx).row_fields(&row_id))
        .expect("the added row exists");
    let secret = fields.secret.expect("a Secret row has the masked field");
    let value_focused = cx.update(|window, cx| secret.read(cx).focus_handle(cx).is_focused(window));
    assert!(value_focused, "the cursor is in the value field");
    type_into(cx, &secret, FAKE_SECRET);
    save(cx);

    assert_eq!(
        stored(memory.as_ref(), &environment, "api_key").as_deref(),
        Some(FAKE_SECRET),
        "the secret's value went to the keychain"
    );
    let saved = file_variables(root.path());
    assert_eq!(saved, vec![variable("api_key", None, VariableKind::Secret)]);
    assert_eq!(
        *answers.borrow(),
        vec![VariableCreated {
            ticket: 7,
            name: "api_key".to_string()
        }],
        "the ticket is answered with the saved key"
    );
}

#[gpui::test]
fn test_an_empty_scope_offers_the_add_button(cx: &mut TestAppContext) {
    let environment = staging(Vec::new());
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let keychain: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = editor_window(cx, keychain);
    let editor = open_editor(cx, &workspace, inputs(root.path(), &environment), Open);

    let button = cx
        .debug_bounds("env-editor-add")
        .expect("No variables yet. comes with the add button");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    let rows = cx.read(|cx| editor.read(cx).displayed_rows(cx));
    assert_eq!(rows.len(), 1, "the click added a row");
    assert_eq!(rows[0].kind, "Default");
}

#[gpui::test]
fn test_a_delete_moves_the_cursor_to_the_next_row_then_the_previous_then_add(
    cx: &mut TestAppContext,
) {
    let environment = staging(vec![
        variable("a", Some("1"), VariableKind::Default),
        variable("b", Some("2"), VariableKind::Default),
    ]);
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let keychain: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = editor_window(cx, keychain);
    let editor = open_editor(cx, &workspace, inputs(root.path(), &environment), Open);
    let ids = cx.read(|cx| editor.read(cx).row_ids());
    let (first, second) = (ids[0].clone(), ids[1].clone());
    let key_focused = |cx: &mut VisualTestContext, row_id: &str| {
        cx.update(|window, cx| {
            editor
                .read(cx)
                .row_fields(row_id)
                .is_some_and(|fields| fields.key.read(cx).focus_handle(cx).is_focused(window))
        })
    };

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.delete_row(&first, window, cx)));
    assert!(
        key_focused(cx, &second),
        "the next row's key takes the cursor"
    );

    let added = cx
        .update(|window, cx| editor.update(cx, |editor, cx| editor.add_variable(window, cx)))
        .expect("a row is added");
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.delete_row(&added, window, cx)));
    assert!(
        key_focused(cx, &second),
        "with no next row, the previous row's key"
    );

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.delete_row(&second, window, cx)));
    let add_focused = cx.update(|window, cx| editor.read(cx).add_button_focus().is_focused(window));
    assert!(
        add_focused,
        "with no rows left, Add variable takes the cursor"
    );
}

#[gpui::test]
fn test_an_added_row_is_scrolled_into_view(cx: &mut TestAppContext) {
    let names: Vec<String> = (0..30).map(|index| format!("variable_{index}")).collect();
    let environment = staging(
        names
            .iter()
            .map(|name| variable(name, Some("1"), VariableKind::Default))
            .collect(),
    );
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let keychain: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = editor_window(cx, keychain);
    let editor = open_editor(cx, &workspace, inputs(root.path(), &environment), Open);
    let offset =
        |cx: &mut VisualTestContext| cx.read(|cx| editor.read(cx).scroll_handle.offset().y);
    assert_eq!(offset(cx), gpui::px(0.), "the table opens at the top");

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.add_variable(window, cx)));
    draw_window(cx);
    draw_window(cx);

    let scrolled = offset(cx);
    let max = cx.read(|cx| editor.read(cx).scroll_handle.max_offset().y);
    assert!(max > gpui::px(0.), "thirty rows overflow the table");
    assert_eq!(-scrolled, max, "the table is scrolled to the new last row");
}

#[gpui::test]
fn test_open_with_a_default_name_puts_the_cursor_in_the_local_value(cx: &mut TestAppContext) {
    let environment = staging(Vec::new());
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let keychain: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = editor_window(cx, keychain);
    let editor = open_editor(
        cx,
        &workspace,
        inputs(root.path(), &environment),
        Open {
            add: Some("page_size".to_string()),
            secret: false,
            ticket: None,
        },
    );
    let row_id = cx
        .read(|cx| editor.read(cx).row_ids())
        .first()
        .cloned()
        .expect("the added row");
    let (local_focused, shared_focused) = cx.update(|window, cx| {
        let fields = editor
            .read(cx)
            .row_fields(&row_id)
            .expect("the added row exists");
        let focused = |field: Option<Entity<text_input::TextInput>>| {
            field.is_some_and(|field| field.read(cx).focus_handle(cx).is_focused(window))
        };
        (focused(fields.local), focused(fields.shared))
    });
    assert!(
        local_focused,
        "a Default row's cursor is in its local value"
    );
    assert!(
        !shared_focused,
        "never in the shared value, which is committed"
    );
}
