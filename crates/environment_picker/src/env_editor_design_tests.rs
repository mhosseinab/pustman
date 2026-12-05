//! The variables editor's design-board states (page "06 Environments"): the duplicate-key
//! outline's rows and the note under the table. Every value is obviously fake.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind};
use gpui::{Entity, TestAppContext, VisualTestContext};
use storage::{LocalStore, LocalValue};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;
use workspace_store::{Item, ItemBody};

use super::tab::{EMPTY_HELPER_TEXT, NO_MATCHES_TEXT};
use super::test_lookup::active_editor;
use super::{EditTarget, EnvEditor, EnvEditorInputs, Open, install_inputs};

const ENVIRONMENT_FILE: &str = "environments/development.environment.json";

fn variable(key: &str, value: &str) -> Variable {
    Variable {
        key: key.to_string(),
        value: Some(value.to_string()),
        kind: VariableKind::Default,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn environment(variables: Vec<Variable>) -> Environment {
    Environment {
        id: ItemId::new(),
        name: "Development".to_string(),
        variables,
        extra: BTreeMap::new(),
    }
}

fn open_editor<'a>(
    root: &Path,
    environment: &Environment,
    cx: &'a mut TestAppContext,
) -> (Entity<EnvEditor>, &'a mut VisualTestContext) {
    let mut store = LocalStore::open(root.join("local.db")).expect("the local store opens");
    store.migrate().expect("the schema migrates");
    let item = Item {
        body: ItemBody::Environment(environment.clone()),
        dir: PathBuf::from("environments"),
        path: Some(PathBuf::from(ENVIRONMENT_FILE)),
    };
    let inputs = EnvEditorInputs {
        workspace_id: "workspace-a".to_string(),
        workspace_root: root.to_path_buf(),
        target: EditTarget::new(item).expect("an environment is editable"),
        local_values: Vec::<LocalValue>::new(),
        store: Arc::new(Mutex::new(store)),
    };
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        workspace::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| {
        window.activate_window();
        install_inputs(cx, inputs);
    });
    cx.dispatch_action(Open);
    cx.run_until_parked();
    draw_window(cx);
    let editor = cx
        .read(|cx| workspace.read_with(cx, active_editor))
        .expect("env_editor::Open opens the variables tab");
    (editor, cx)
}

#[gpui::test]
fn test_a_key_two_rows_share_is_flagged_on_both_rows(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    let environment = environment(vec![
        variable("base_url", "https://api.example.test"),
        variable("shop_url", "https://shop.example.test"),
    ]);
    let (editor, cx) = open_editor(root.path(), &environment, cx);
    assert!(
        cx.read(|cx| editor.read(cx).duplicate_keys(cx)).is_empty(),
        "unique keys outline nothing"
    );

    cx.update(|_window, cx| {
        let field = editor.read(cx).rows[1].key_input.clone();
        field.update(cx, |field, cx| field.set_text("base_url ", cx));
    });
    draw_window(cx);

    let duplicates = cx.read(|cx| editor.read(cx).duplicate_keys(cx));
    assert_eq!(
        duplicates.into_iter().collect::<Vec<_>>(),
        vec!["base_url".to_string()],
        "the shared key is flagged, compared the way a save compares it (trimmed)"
    );
}

#[gpui::test]
fn test_the_note_under_the_table_says_why_it_shows_no_rows(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    let environment = environment(vec![variable("base_url", "https://api.example.test")]);
    let (editor, cx) = open_editor(root.path(), &environment, cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).note()),
        None,
        "a table with rows needs no note"
    );

    cx.update(|_window, cx| {
        let filter = editor.read(cx).filter_field();
        filter.update(cx, |field, cx| field.set_text("stripe", cx));
    });
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| editor.read(cx).note()),
        Some(NO_MATCHES_TEXT),
        "a filter that hides every row says so"
    );
}

#[gpui::test]
fn test_a_new_environment_notes_that_it_has_no_variables_yet(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    let (editor, cx) = open_editor(root.path(), &environment(Vec::new()), cx);

    assert_eq!(
        cx.read(|cx| editor.read(cx).note()),
        Some(EMPTY_HELPER_TEXT),
        "an empty environment tells the user how to add the first variable"
    );
}
