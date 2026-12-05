//! The variables editor as a workspace tab, driven the way a user drives it:
//! `env_editor::Open` through GPUI's action dispatch, typing into the tab's own fields,
//! `workspace::CloseTab` and Ctrl+S as the app's keymap binds them — against a real
//! workspace folder and a real `storage::LocalStore`. Every value is obviously fake.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind};
use gpui::{App, Entity, Focusable, KeyBinding, TestAppContext, VisualTestContext, Window};
use pustman_actions::workspace::{CloseTab, Save as WorkspaceSave};
use storage::{LocalStore, LocalValue};
use ui::test_support::{draw_window, init_test};
use workspace::{ItemFactory, Restore, SAVE_DEBOUNCE, Workspace};
use workspace_store::{Item, ItemBody};

use super::test_lookup::active_editor;
use super::{EditTarget, EnvEditor, EnvEditorInputs, Open, install_inputs};

const WORKSPACE_ID: &str = "workspace-a";
const ENVIRONMENT_FILE: &str = "environments/staging.environment.json";
const BASE_URL: &str = "https://api.example.test";

fn variable(key: &str, value: Option<&str>) -> Variable {
    Variable {
        key: key.to_string(),
        value: value.map(str::to_string),
        kind: VariableKind::Default,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn staging() -> Environment {
    Environment {
        id: ItemId::new(),
        name: "Staging".to_string(),
        variables: vec![
            variable("base_url", Some(BASE_URL)),
            variable("api_token", Some("token-REDACTED-example")),
        ],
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

fn inputs(
    root: &Path,
    environment: &Environment,
    store: Arc<Mutex<LocalStore>>,
) -> EnvEditorInputs {
    let item = Item {
        body: ItemBody::Environment(environment.clone()),
        dir: PathBuf::from("environments"),
        path: Some(PathBuf::from(ENVIRONMENT_FILE)),
    };
    EnvEditorInputs {
        workspace_id: WORKSPACE_ID.to_string(),
        workspace_root: root.to_path_buf(),
        target: EditTarget::new(item).expect("an environment is editable"),
        local_values: Vec::<LocalValue>::new(),
        store,
    }
}

/// A workspace window with this crate wired up and the app's own Ctrl+S binding:
/// `workspace::Save` over the `Workspace` context, as `assets/keymaps/` binds it.
fn editor_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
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
    (workspace, cx)
}

fn dispatch_open(cx: &mut VisualTestContext, action: Open) {
    cx.dispatch_action(action);
    cx.run_until_parked();
    draw_window(cx);
}

fn active(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Entity<EnvEditor>> {
    cx.read(|cx| workspace.read_with(cx, active_editor))
}

fn open_tab(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    inputs: EnvEditorInputs,
) -> Entity<EnvEditor> {
    cx.update(|_window, cx| install_inputs(cx, inputs));
    dispatch_open(cx, Open);
    active(workspace, cx).expect("env_editor::Open opens the variables tab")
}

/// How many variables tabs the center pane holds, and how many tabs in all.
fn tab_counts(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> (usize, usize) {
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        let editors = super::open_editors(workspace, cx).len();
        let all = workspace.center_pane().read(cx).item_ids().len();
        (editors, all)
    })
}

fn file_value(root: &Path, key: &str) -> Option<String> {
    let bytes = std::fs::read(root.join(ENVIRONMENT_FILE)).expect("the environment file reads");
    let file: serde_json::Value = serde_json::from_slice(&bytes).expect("the file is JSON");
    file["variables"]
        .as_array()
        .and_then(|variables| variables.iter().find(|variable| variable["key"] == key))
        .and_then(|variable| variable["value"].as_str().map(str::to_string))
}

#[gpui::test]
fn test_opening_a_scope_twice_keeps_one_tab_and_activates_it(cx: &mut TestAppContext) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let store = open_store(&root.path().join("local.db"));
    let (workspace, cx) = editor_window(cx);

    let editor = open_tab(&workspace, cx, inputs(root.path(), &environment, store));
    assert_eq!(
        cx.read(|cx| editor.read(cx).title()).as_ref(),
        "Staging",
        "the tab is titled with the environment's name"
    );
    // Another tab takes the front, as a request tab would.
    cx.update(|_window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.new_tab(cx))
        })
    });
    assert!(
        active(&workspace, cx).is_none(),
        "the other tab is in front"
    );

    dispatch_open(cx, Open);

    assert_eq!(
        tab_counts(&workspace, cx),
        (1, 2),
        "the second Open opens no second variables tab"
    );
    assert_eq!(
        active(&workspace, cx).map(|active| active.entity_id()),
        Some(editor.entity_id()),
        "the second Open brings the scope's one tab to the front"
    );
}

#[gpui::test]
fn test_open_with_a_name_on_an_open_tab_adds_the_row_there(cx: &mut TestAppContext) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let store = open_store(&root.path().join("local.db"));
    let (workspace, cx) = editor_window(cx);
    let editor = open_tab(&workspace, cx, inputs(root.path(), &environment, store));

    dispatch_open(
        cx,
        Open {
            add: Some("page_size".to_string()),
            secret: false,
            ticket: None,
        },
    );

    assert_eq!(tab_counts(&workspace, cx), (1, 1), "still one tab");
    let keys: Vec<String> = cx.read(|cx| {
        editor
            .read(cx)
            .displayed_rows(cx)
            .into_iter()
            .map(|row| row.key)
            .collect()
    });
    assert_eq!(
        keys,
        vec!["base_url", "api_token", "page_size"],
        "the named row is added to the tab that was already open"
    );
    assert!(
        cx.read(|cx| editor.read(cx).has_unsaved_changes()),
        "an added row marks the tab dirty"
    );
}

#[gpui::test]
fn test_closing_a_dirty_tab_asks_before_discarding(cx: &mut TestAppContext) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let store = open_store(&root.path().join("local.db"));
    let (workspace, cx) = editor_window(cx);
    let editor = open_tab(&workspace, cx, inputs(root.path(), &environment, store));
    assert!(
        !cx.read(|cx| editor.read(cx).has_unsaved_changes()),
        "a tab that only opened is clean"
    );

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.set_shared_value("base_url", "https://edited.example.test", cx));
        })
    });
    let tab_dirty = cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .is_some_and(|item| item.is_dirty(cx))
    });
    assert!(tab_dirty, "an edit puts the dirty dot on the tab");

    cx.dispatch_action(CloseTab);
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        active(&workspace, cx).is_some(),
        "a dirty tab is not closed on the first ask"
    );
    assert!(
        cx.read(|cx| editor.read(cx).is_confirming_close()),
        "the tab asks Save, Discard or Cancel"
    );
    assert!(
        cx.debug_bounds(super::CLOSE_CONFIRM_SELECTOR).is_some(),
        "the question is on screen"
    );

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.cancel_close(window, cx)));
    draw_window(cx);
    assert!(
        active(&workspace, cx).is_some(),
        "Cancel keeps the tab open"
    );

    cx.dispatch_action(CloseTab);
    cx.run_until_parked();
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.discard_and_close(window, cx)));
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(tab_counts(&workspace, cx), (0, 0), "Discard closes the tab");
    assert_eq!(
        file_value(root.path(), "base_url").as_deref(),
        Some(BASE_URL),
        "Discard writes nothing"
    );
}

#[gpui::test]
fn test_closing_a_clean_tab_closes_it_at_once(cx: &mut TestAppContext) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let store = open_store(&root.path().join("local.db"));
    let (workspace, cx) = editor_window(cx);
    open_tab(&workspace, cx, inputs(root.path(), &environment, store));

    cx.dispatch_action(CloseTab);
    cx.run_until_parked();

    assert_eq!(
        tab_counts(&workspace, cx),
        (0, 0),
        "nothing to lose, nothing asked"
    );
}

#[gpui::test]
fn test_the_filter_hides_rows_by_name_and_never_matches_values(cx: &mut TestAppContext) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let store = open_store(&root.path().join("local.db"));
    let (workspace, cx) = editor_window(cx);
    let editor = open_tab(&workspace, cx, inputs(root.path(), &environment, store));
    let ids = cx.read(|cx| editor.read(cx).row_ids());
    let filter = cx.read(|cx| editor.read(cx).filter_field());

    // "api" is in `api_token`'s name and in `base_url`'s value.
    cx.update(|_window, cx| filter.update(cx, |field, cx| field.set_text("API", cx)));
    assert_eq!(
        cx.read(|cx| editor.read(cx).visible_row_ids()),
        vec![ids[1].clone()],
        "the filter matches names, case-insensitively, and never a value"
    );

    // Text that only a value carries matches nothing.
    cx.update(|_window, cx| filter.update(cx, |field, cx| field.set_text("example", cx)));
    assert!(
        cx.read(|cx| editor.read(cx).visible_row_ids()).is_empty(),
        "a value's text never makes its row match"
    );

    cx.update(|_window, cx| filter.update(cx, |field, cx| field.set_text("", cx)));
    assert_eq!(
        cx.read(|cx| editor.read(cx).visible_row_ids()),
        ids,
        "an empty filter shows every row"
    );
    assert!(
        !cx.read(|cx| editor.read(cx).has_unsaved_changes()),
        "filtering is not an edit"
    );
}

#[gpui::test]
fn test_typing_in_the_placeholder_row_creates_a_row_and_a_new_placeholder(cx: &mut TestAppContext) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let store = open_store(&root.path().join("local.db"));
    let (workspace, cx) = editor_window(cx);
    let editor = open_tab(&workspace, cx, inputs(root.path(), &environment, store));
    let placeholder = cx.read(|cx| editor.read(cx).placeholder_field());
    assert!(
        cx.debug_bounds(super::PLACEHOLDER_ROW_SELECTOR).is_some(),
        "the placeholder row is drawn"
    );

    cx.update(|window, cx| {
        let handle = placeholder.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    cx.simulate_input("p");
    cx.run_until_parked();
    cx.simulate_input("age");
    cx.run_until_parked();
    draw_window(cx);

    let rows = cx.read(|cx| editor.read(cx).displayed_rows(cx));
    assert_eq!(rows.len(), 3, "typing a name made one real row");
    assert_eq!(
        rows.last().map(|row| row.key.as_str()),
        Some("page"),
        "the keystrokes after the first land in the new row's key field"
    );
    assert!(
        cx.read(|cx| placeholder.read(cx).text()).is_empty(),
        "the placeholder is empty again, ready for the next variable"
    );
    assert!(
        cx.debug_bounds(super::PLACEHOLDER_ROW_SELECTOR).is_some(),
        "the placeholder row is still last"
    );
    assert!(
        cx.read(|cx| editor.read(cx).has_unsaved_changes()),
        "the new row marks the tab dirty"
    );
}

#[gpui::test]
fn test_the_tab_is_skipped_by_the_restore_after_a_restart(cx: &mut TestAppContext) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let store = open_store(&root.path().join("local.db"));
    let (workspace, cx) = editor_window(cx);
    let factory: ItemFactory = Arc::new(
        |_item_id: &str, _draft: Option<String>, _window: &mut Window, _cx: &mut App| None,
    );
    let _restore = cx.update(|window, cx| {
        Restore::attach(
            &workspace,
            Arc::clone(&store),
            WORKSPACE_ID.to_string(),
            factory,
            window,
            cx,
        )
    });
    cx.run_until_parked();
    open_tab(
        &workspace,
        cx,
        inputs(root.path(), &environment, Arc::clone(&store)),
    );

    cx.executor().advance_clock(SAVE_DEBOUNCE * 2);
    cx.run_until_parked();

    let (open_tabs, layouts) = {
        let store = store.lock().expect("the store is not poisoned");
        (
            store
                .open_tabs()
                .list(WORKSPACE_ID)
                .expect("the open tabs read"),
            store.layout().list().expect("the layouts read"),
        )
    };
    assert!(
        layouts
            .iter()
            .any(|layout| layout.workspace_id == WORKSPACE_ID),
        "the restore saved the window after the tab opened"
    );
    assert!(
        open_tabs.is_empty(),
        "the variables tab is session-only: nothing a restart would reopen is stored"
    );
}

#[gpui::test]
fn test_ctrl_s_saves_the_tab_through_the_app_keymap(cx: &mut TestAppContext) {
    let environment = staging();
    let root = tempfile::tempdir().expect("the workspace folder opens");
    workspace_with(root.path(), &environment);
    let store = open_store(&root.path().join("local.db"));
    let (workspace, cx) = editor_window(cx);
    let editor = open_tab(&workspace, cx, inputs(root.path(), &environment, store));
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.set_shared_value("base_url", "https://edited.example.test", cx));
        })
    });
    draw_window(cx);

    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();

    assert_eq!(
        file_value(root.path(), "base_url").as_deref(),
        Some("https://edited.example.test"),
        "Ctrl+S (`workspace::Save`) wrote the tab's edit to the file"
    );
    assert_eq!(
        tab_counts(&workspace, cx),
        (0, 0),
        "a save that lands closes the tab"
    );
}
