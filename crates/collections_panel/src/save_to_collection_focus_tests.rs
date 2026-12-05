//! The picker's keyboard stays inside it and it goes when its workspace does
//! — Tab and Shift-Tab cycle the list, Cancel and Save and never reach the editor
//! behind it; the picker closes when its window opens another workspace. And the tree's
//! own menus give the keyboard back to the tree when they close.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use api_model::{Auth, Collection, GraphQlRequest, ItemId, Request};
use gpui::{AppContext, Entity, FocusHandle, Focusable, TestAppContext, VisualTestContext};
use request_editor::save::UntitledSave;
use ui::test_support::{draw_window, init_test};
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

use super::{SaveToCollectionModal, Target};
use crate::crud::ShowRowActions;
use crate::tree::{CollectionsTree, container_rows};

/// A workspace folder holding one collection.
fn workspace_folder() -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Focus workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        directory.path().join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let collection = Collection {
        id: ItemId::new(),
        name: "Orders API".to_owned(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: Vec::new(),
        children: Vec::new(),
        extra: BTreeMap::new(),
    };
    workspace_store::save_item(
        directory.path(),
        &Item {
            body: ItemBody::Collection(collection),
            dir: PathBuf::from("collections"),
            path: None,
        },
    )
    .expect("the collection is written");
    directory
}

fn save() -> UntitledSave {
    UntitledSave {
        request: Request::GraphQl(GraphQlRequest {
            id: ItemId::new(),
            name: "Viewer".to_owned(),
            url: String::new(),
            headers: Vec::new(),
            auth: Auth::None,
            query: String::new(),
            variables: String::new(),
            operation_name: None,
            settings: None,
            extra: BTreeMap::new(),
        }),
        queued: Box::new(|_cx| {}),
        landed: Box::new(|_placed, _cx| {}),
    }
}

struct Opened<'a> {
    workspace: Entity<Workspace>,
    tree: Entity<CollectionsTree>,
    cx: &'a mut VisualTestContext,
}

/// A workspace window (with its open-workspace state) whose Collections panel shows
/// `root`.
fn open_window<'a>(root: &Path, cx: &'a mut TestAppContext) -> Opened<'a> {
    cx.update(init_test);
    cx.update(|cx| {
        workspace::init(cx);
        text_input::init(cx);
        crate::crud::init(cx);
        crate::navigation::init(cx);
        super::init(cx);
    });
    let snapshot = workspace_store::open(root).expect("the fixture workspace reads");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let tree = cx.update(|window, cx| {
        let tree = cx.new(|cx| CollectionsTree::new_in_window(snapshot, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(tree.clone(), window, cx);
        });
        tree
    });
    cx.run_until_parked();
    draw_window(cx);
    Opened {
        workspace,
        tree,
        cx,
    }
}

fn open_picker(opened: &mut Opened<'_>) {
    let targets = opened.cx.read(|cx| {
        container_rows(&opened.tree.read(cx).snapshot)
            .into_iter()
            .filter_map(Target::of)
            .collect::<Vec<_>>()
    });
    let weak = opened.tree.downgrade();
    let opener = opened
        .cx
        .read(|cx| WorkspaceOpen::for_window(opened.workspace.entity_id(), cx));
    let workspace = opened.workspace.clone();
    opened.cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, move |_window, cx| {
                SaveToCollectionModal::new(weak, opener, targets, save(), cx)
            });
        });
    });
    opened.cx.run_until_parked();
    draw_window(opened.cx);
}

fn picker(opened: &Opened<'_>) -> Option<Entity<SaveToCollectionModal>> {
    opened.cx.read(|cx| {
        opened
            .workspace
            .read(cx)
            .modal_layer()
            .active_modal::<SaveToCollectionModal>()
    })
}

/// Which of the picker's tab stops has the keyboard: 0 the list, 1 Cancel, 2 Save.
fn focused_stop(opened: &mut Opened<'_>) -> Option<usize> {
    let modal = picker(opened)?;
    let stops: Vec<FocusHandle> = opened.cx.read(|cx| {
        let modal = modal.read(cx);
        vec![
            modal.focus_handle.clone(),
            modal.cancel_focus.clone(),
            modal.save_focus.clone(),
        ]
    });
    opened
        .cx
        .update(|window, _cx| stops.iter().position(|stop| stop.is_focused(window)))
}

#[gpui::test]
fn test_tab_and_shift_tab_cycle_inside_the_picker(cx: &mut TestAppContext) {
    let directory = workspace_folder();
    let mut opened = open_window(directory.path(), cx);
    open_picker(&mut opened);
    assert_eq!(
        focused_stop(&mut opened),
        Some(0),
        "the list has the keyboard first"
    );

    let mut seen = Vec::new();
    for _ in 0..3 {
        opened.cx.simulate_keystrokes("tab");
        seen.push(focused_stop(&mut opened));
    }
    assert_eq!(
        seen,
        vec![Some(1), Some(2), Some(0)],
        "Tab goes list → Cancel → Save and wraps to the list"
    );
    opened.cx.simulate_keystrokes("shift-tab");
    assert_eq!(
        focused_stop(&mut opened),
        Some(2),
        "Shift-Tab wraps back to Save, never out of the dialog"
    );
}

#[gpui::test]
fn test_the_picker_closes_when_its_window_opens_another_workspace(cx: &mut TestAppContext) {
    let directory = workspace_folder();
    let other = workspace_folder();
    let mut opened = open_window(directory.path(), cx);
    open_picker(&mut opened);
    assert!(picker(&opened).is_some(), "the picker is open");

    let opener = opened
        .cx
        .read(|cx| WorkspaceOpen::for_window(opened.workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = other.path().to_path_buf();
    opened
        .cx
        .update(|_, cx| opener.update(cx, |opener, cx| opener.open_folder(root, cx)));
    opened.cx.run_until_parked();
    draw_window(opened.cx);

    assert!(
        picker(&opened).is_none(),
        "its targets belonged to the workspace the window left"
    );
}

#[gpui::test]
fn test_escape_from_the_row_menu_gives_the_keyboard_back_to_the_tree(cx: &mut TestAppContext) {
    let directory = workspace_folder();
    let opened = open_window(directory.path(), cx);
    let focus = opened.cx.read(|cx| opened.tree.read(cx).focus_handle(cx));
    opened.cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(opened.cx);
    opened.cx.simulate_keystrokes("down");
    opened.cx.dispatch_action(ShowRowActions);
    opened.cx.run_until_parked();
    draw_window(opened.cx);
    assert!(
        !opened.cx.update(|window, _cx| focus.is_focused(window)),
        "the menu has the keyboard while it is open"
    );

    opened.cx.simulate_keystrokes("escape");
    opened.cx.run_until_parked();
    draw_window(opened.cx);

    assert!(
        opened.cx.update(|window, _cx| focus.is_focused(window)),
        "closing the menu gives the keyboard back to the tree"
    );
}
