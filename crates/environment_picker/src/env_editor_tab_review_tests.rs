//! The variables tab's review fixes: no edit is lost to a save in flight
//! or to a write from outside the tab, and the tab's own close paths — Escape, the
//! close bar's Save — behave. Driven through the tab's own controls against a real
//! workspace folder and a real `storage::LocalStore`. Every value is obviously fake.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind};
use gpui::{Entity, EntityInputHandler, KeyBinding, TestAppContext, VisualTestContext};
use pustman_actions::workspace::{CloseTab, Save as WorkspaceSave};
use storage::{LocalStore, LocalValue};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace_store::{Item, ItemBody};

use super::test_lookup::active_editor;
use super::{
    EDITED_WHILE_SAVING_MESSAGE, EditTarget, EnvEditor, EnvEditorInputs, Open, install_inputs,
};

const WORKSPACE_ID: &str = "workspace-a";
const ENVIRONMENT_FILE: &str = "environments/staging.environment.json";
const BASE_URL: &str = "https://api.example.test";
const EDITED_URL: &str = "https://edited.example.test";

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

fn plain_staging() -> Environment {
    staging(vec![
        variable("base_url", Some(BASE_URL), VariableKind::Default),
        variable("page_size", Some("50"), VariableKind::Default),
    ])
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

/// A workspace window with `environment` on disk and its editor open as the active tab.
fn open_tab<'a>(
    cx: &'a mut TestAppContext,
    environment: &Environment,
) -> (
    tempfile::TempDir,
    Entity<Workspace>,
    Entity<EnvEditor>,
    &'a mut VisualTestContext,
) {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), environment);
    let store = open_store(&root.path().join("local.db"));
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        workspace::init(cx);
        crate::init(cx);
        cx.bind_keys([KeyBinding::new("ctrl-s", WorkspaceSave, Some("Workspace"))]);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    let item = Item {
        body: ItemBody::Environment(environment.clone()),
        dir: PathBuf::from("environments"),
        path: Some(PathBuf::from(ENVIRONMENT_FILE)),
    };
    let inputs = EnvEditorInputs {
        workspace_id: WORKSPACE_ID.to_string(),
        workspace_root: root.path().to_path_buf(),
        target: EditTarget::new(item).expect("an environment is editable"),
        local_values: Vec::<LocalValue>::new(),
        store,
    };
    cx.update(|_window, cx| install_inputs(cx, inputs));
    cx.dispatch_action(Open);
    cx.run_until_parked();
    draw_window(cx);
    let editor = active(&workspace, cx).expect("env_editor::Open opens the variables tab");
    (root, workspace, editor, cx)
}

fn active(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Entity<EnvEditor>> {
    cx.read(|cx| workspace.read_with(cx, active_editor))
}

fn tab_count(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> usize {
    cx.read(|cx| workspace.read(cx).center_pane().read(cx).item_ids().len())
}

fn dirty(editor: &Entity<EnvEditor>, cx: &VisualTestContext) -> bool {
    cx.read(|cx| editor.read(cx).has_unsaved_changes())
}

fn file_value(root: &Path, key: &str) -> Option<String> {
    let bytes = std::fs::read(root.join(ENVIRONMENT_FILE)).expect("the environment file reads");
    let file: serde_json::Value = serde_json::from_slice(&bytes).expect("the file is JSON");
    file["variables"]
        .as_array()
        .and_then(|variables| variables.iter().find(|variable| variable["key"] == key))
        .and_then(|variable| variable["value"].as_str().map(str::to_string))
}

fn edit_base_url(editor: &Entity<EnvEditor>, cx: &mut VisualTestContext) {
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.set_shared_value("base_url", EDITED_URL, cx));
        })
    });
}

#[gpui::test]
fn test_typing_while_a_save_runs_is_refused(cx: &mut TestAppContext) {
    let (root, workspace, editor, cx) = open_tab(cx, &plain_staging());
    edit_base_url(&editor, cx);
    let field = cx
        .read(|cx| editor.read(cx).shared_value_field("page_size"))
        .expect("an ordinary row has a shared field");

    // The save starts and, before it lands, the user types — the keyboard's own path.
    let typed_while_saving = cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.save(window, cx));
        assert!(editor.read(cx).is_saving(), "the save is in flight");
        field.update(cx, |field, cx| {
            field.replace_text_in_range(None, "999", window, cx)
        });
        field.read(cx).text()
    });
    assert_eq!(
        typed_while_saving, "50",
        "a field takes no typing while its save runs: the save would close the tab on it"
    );

    cx.run_until_parked();
    assert_eq!(
        file_value(root.path(), "base_url").as_deref(),
        Some(EDITED_URL),
        "the save itself lands"
    );
    assert_eq!(
        tab_count(&workspace, cx),
        0,
        "a save with nothing left unsaved closes the tab"
    );
}

#[gpui::test]
fn test_a_change_that_lands_while_saving_keeps_the_tab_open_and_dirty(cx: &mut TestAppContext) {
    let (root, workspace, editor, cx) = open_tab(cx, &plain_staging());
    edit_base_url(&editor, cx);
    let field = cx
        .read(|cx| editor.read(cx).shared_value_field("page_size"))
        .expect("an ordinary row has a shared field");

    // A path that sets text directly (an outside write, say) — not the keyboard.
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.save(window, cx));
        field.update(cx, |field, cx| field.set_text("75", cx));
    });
    cx.run_until_parked();

    assert_eq!(
        file_value(root.path(), "page_size").as_deref(),
        Some("50"),
        "the save wrote what it collected when it started"
    );
    assert_eq!(
        active(&workspace, cx).map(|active| active.entity_id()),
        Some(editor.entity_id()),
        "the tab stays open on the change the save did not write"
    );
    assert!(dirty(&editor, cx), "and it stays dirty");
    assert_eq!(
        cx.read(|cx| editor.read(cx).error()).as_deref(),
        Some(EDITED_WHILE_SAVING_MESSAGE),
        "and it says why it did not close"
    );
}

#[gpui::test]
fn test_discard_is_unavailable_while_saving(cx: &mut TestAppContext) {
    let (root, workspace, editor, cx) = open_tab(cx, &plain_staging());
    edit_base_url(&editor, cx);

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.save(window, cx);
            editor.discard_and_close(window, cx);
        })
    });
    assert_eq!(
        tab_count(&workspace, cx),
        1,
        "Discard does nothing while a save is writing the very edits it would discard"
    );

    cx.run_until_parked();
    assert_eq!(
        file_value(root.path(), "base_url").as_deref(),
        Some(EDITED_URL),
        "the save lands as asked"
    );
}

#[gpui::test]
fn test_an_outside_write_never_replaces_a_local_value_the_user_edited(cx: &mut TestAppContext) {
    let (_root, _workspace, editor, cx) = open_tab(cx, &plain_staging());

    // Untouched: the field follows the stored value and the tab stays clean.
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.apply_stored_local_value("page_size", "100", cx));
        })
    });
    let page_size = cx
        .read(|cx| editor.read(cx).local_value_field("page_size"))
        .expect("an ordinary row has a local field");
    assert_eq!(cx.read(|cx| page_size.read(cx).text()), "100");
    assert!(
        !dirty(&editor, cx),
        "a stored value is not an unsaved change"
    );

    // Edited: the user's text stays and so does the dirty dot.
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.set_local_value("base_url", "https://mine.example.test", cx));
            assert!(editor.apply_stored_local_value("base_url", "https://theirs.example.test", cx));
        })
    });
    let base_url = cx
        .read(|cx| editor.read(cx).local_value_field("base_url"))
        .expect("an ordinary row has a local field");
    assert_eq!(
        cx.read(|cx| base_url.read(cx).text()),
        "https://mine.example.test",
        "an outside write never replaces what the user typed"
    );
    assert!(dirty(&editor, cx), "the user's edit is still unsaved");
}

#[gpui::test]
fn test_escape_closes_a_clean_tab_and_asks_on_a_dirty_one(cx: &mut TestAppContext) {
    let (_root, workspace, editor, cx) = open_tab(cx, &plain_staging());
    edit_base_url(&editor, cx);
    draw_window(cx);

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(
        tab_count(&workspace, cx),
        1,
        "a dirty tab is not closed by Escape"
    );
    assert!(
        cx.read(|cx| editor.read(cx).is_confirming_close()),
        "Escape asks Save, Discard or Cancel"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        !cx.read(|cx| editor.read(cx).is_confirming_close()),
        "a second Escape is the question's Cancel"
    );

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.set_shared_value("base_url", BASE_URL, cx));
        })
    });
    assert!(
        !dirty(&editor, cx),
        "undoing the edit by hand makes the tab clean"
    );
    cx.update(|window, cx| {
        let handle = editor.read(cx).focus_handle.clone();
        window.focus(&handle, cx);
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(tab_count(&workspace, cx), 0, "Escape closes a clean tab");
}

#[gpui::test]
fn test_the_close_bars_save_saves_then_closes(cx: &mut TestAppContext) {
    let (root, workspace, editor, cx) = open_tab(cx, &plain_staging());
    edit_base_url(&editor, cx);

    cx.dispatch_action(CloseTab);
    cx.run_until_parked();
    assert!(cx.read(|cx| editor.read(cx).is_confirming_close()));
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.save_and_close(window, cx)));
    cx.run_until_parked();

    assert_eq!(
        file_value(root.path(), "base_url").as_deref(),
        Some(EDITED_URL),
        "the close bar's Save writes the edit"
    );
    assert_eq!(
        tab_count(&workspace, cx),
        0,
        "and the tab closes once it lands"
    );
}

#[gpui::test]
fn test_typing_into_a_secret_and_reverting_it_leaves_the_tab_clean(cx: &mut TestAppContext) {
    let environment = staging(vec![variable("api_key", None, VariableKind::Secret)]);
    let (_root, _workspace, editor, cx) = open_tab(cx, &environment);
    let secret = cx
        .read(|cx| editor.read(cx).secret_value_field("api_key"))
        .expect("a secret row has the masked field");
    let opened = cx.read(|cx| secret.read(cx).text());

    cx.update(|_window, cx| {
        secret.update(cx, |field, cx| {
            field.set_text("secret-REDACTED-example", cx)
        })
    });
    assert!(dirty(&editor, cx), "a typed secret is an unsaved change");
    cx.update(|_window, cx| secret.update(cx, |field, cx| field.set_text(&opened, cx)));
    assert!(!dirty(&editor, cx), "putting it back as it opened is not");
}
