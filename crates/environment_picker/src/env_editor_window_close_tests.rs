//! Closing the window (and with the last window, the app) while a variables tab holds
//! unsaved changes asks Save, Discard or Cancel first, as closing the tab does.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind};
use gpui::{Entity, TestAppContext, VisualTestContext};
use storage::{LocalStore, LocalValue};
use ui::test_support::{draw_window, init_test};
use workspace::{CloseWindow, Workspace};
use workspace_store::{Item, ItemBody};

use super::test_lookup::active_editor;
use super::{EditTarget, EnvEditor, EnvEditorInputs, Open, install_inputs};

const ENVIRONMENT_FILE: &str = "environments/staging.environment.json";

fn staging() -> Environment {
    Environment {
        id: ItemId::new(),
        name: "Staging".to_string(),
        variables: vec![Variable {
            key: "base_url".to_string(),
            value: Some("https://api.example.test".to_string()),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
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
    std::fs::create_dir_all(root.join("environments")).expect("the folder is created");
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_vec_pretty(&workspace_file).expect("serializes"),
    )
    .expect("pustman.json is written");
    std::fs::write(
        root.join(ENVIRONMENT_FILE),
        serde_json::to_vec_pretty(environment).expect("serializes"),
    )
    .expect("the environment file is written");
}

fn inputs(root: &Path, environment: &Environment) -> EnvEditorInputs {
    let mut store = LocalStore::open(root.join("local.db")).expect("the local store opens");
    store.migrate().expect("the schema migrates");
    EnvEditorInputs {
        workspace_id: "workspace-a".to_string(),
        workspace_root: root.to_path_buf(),
        target: EditTarget::new(Item {
            body: ItemBody::Environment(environment.clone()),
            dir: PathBuf::from("environments"),
            path: Some(PathBuf::from(ENVIRONMENT_FILE)),
        })
        .expect("an environment is editable"),
        local_values: Vec::<LocalValue>::new(),
        store: Arc::new(Mutex::new(store)),
    }
}

/// A workspace window holding a variables tab with one unsaved added row.
fn dirty_tab<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
) -> (Entity<EnvEditor>, &'a mut VisualTestContext) {
    let environment = staging();
    workspace_with(root, &environment);
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        workspace::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    cx.update(|_window, cx| install_inputs(cx, inputs(root, &environment)));
    cx.dispatch_action(Open {
        add: Some("page_size".to_string()),
        secret: false,
        ticket: None,
    });
    cx.run_until_parked();
    draw_window(cx);
    let editor = cx
        .read(|cx| workspace.read_with(cx, active_editor))
        .expect("the variables tab is open");
    assert!(cx.read(|cx| editor.read(cx).has_unsaved_changes()));
    (editor, cx)
}

fn window_count(cx: &VisualTestContext) -> usize {
    cx.read(|cx| cx.windows().len())
}

fn close_window(cx: &mut VisualTestContext) {
    cx.dispatch_action(CloseWindow);
    cx.run_until_parked();
}

fn file_has(root: &Path, key: &str) -> bool {
    std::fs::read_to_string(root.join(ENVIRONMENT_FILE))
        .expect("the environment file reads")
        .contains(key)
}

#[gpui::test]
fn test_closing_the_window_on_unsaved_variables_asks_first(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    let (editor, cx) = dirty_tab(cx, root.path());

    close_window(cx);
    assert_eq!(window_count(cx), 1, "the window waits for the answer");
    assert!(cx.read(|cx| editor.read(cx).is_confirming_close()));
}

#[gpui::test]
fn test_cancel_keeps_the_window_and_the_unsaved_variables(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    let (editor, cx) = dirty_tab(cx, root.path());

    close_window(cx);
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.cancel_close(window, cx)));
    cx.run_until_parked();
    assert_eq!(window_count(cx), 1);
    assert!(cx.read(|cx| editor.read(cx).has_unsaved_changes()));
}

#[gpui::test]
fn test_discard_closes_the_window_without_writing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    let (editor, cx) = dirty_tab(cx, root.path());

    close_window(cx);
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.discard_and_close(window, cx)));
    cx.run_until_parked();
    assert_eq!(window_count(cx), 0, "the window closes after Discard");
    assert!(!file_has(root.path(), "page_size"));
}

#[gpui::test]
fn test_save_writes_the_variables_then_closes_the_window(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    let (editor, cx) = dirty_tab(cx, root.path());

    close_window(cx);
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.save_and_close(window, cx)));
    cx.run_until_parked();
    assert!(
        file_has(root.path(), "page_size"),
        "Save writes the new row"
    );
    assert_eq!(
        window_count(cx),
        0,
        "the window closes once the save landed"
    );
}
