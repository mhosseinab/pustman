//! The problem-details popover for the other two problem kinds, and its keyboard path:
//! an invalid-JSON file's details name the line the parse failed at, a duplicate id's
//! details name the file that kept the id, the focused badge opens the details on Enter
//! or Space, and Escape closes them with the keyboard back on the tree.

use std::fs;
use std::path::Path;

use gpui::{
    Entity, FocusHandle, Focusable, Modifiers, MouseButton, MouseDownEvent, TestAppContext,
    VisualTestContext,
};
use ui::test_support::{draw_window, init_test, press_key};

use super::DETAILS_SELECTOR;
use crate::tree::{CollectionsTree, TreeRow};

const WORKSPACE_FILE: &str = "{\n  \"id\": \"01ARZ3NDEKTSV4RRFFQ69G5FAV\",\n  \"name\": \"Problem workspace\",\n  \"format_version\": \"1.0\"\n}\n";

/// A collection file whose JSON breaks on line 3.
const BROKEN_COLLECTION: &str =
    "{\n  \"id\": \"01ARZ3NDEKTSV4RRFFQ69G5FB0\",\n  \"name\": \"Users API\" oops\n}\n";

const DUPLICATED_ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FB1";

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("the fixture directory");
    }
    fs::write(path, text).expect("the fixture file");
}

fn collection(id: &str, name: &str) -> String {
    format!("{{\n  \"id\": \"{id}\",\n  \"name\": \"{name}\",\n  \"order\": []\n}}\n")
}

/// A tree over a scratch workspace holding `files`, with the app's key bindings.
fn open_tree<'a>(
    files: &[(&str, &str)],
    cx: &'a mut TestAppContext,
) -> (
    Entity<CollectionsTree>,
    tempfile::TempDir,
    &'a mut VisualTestContext,
) {
    let root = tempfile::tempdir().expect("a scratch workspace");
    write(root.path(), "pustman.json", WORKSPACE_FILE);
    for (relative, text) in files {
        write(root.path(), relative, text);
    }
    let snapshot = workspace_store::open(root.path()).expect("the scratch workspace opens");
    cx.update(|cx| {
        init_test(cx);
        crate::init(cx);
    });
    let (tree, cx) = cx.add_window_view(|_window, cx| CollectionsTree::new(snapshot, cx));
    cx.run_until_parked();
    draw_window(cx);
    (tree, root, cx)
}

fn problem_row(tree: &Entity<CollectionsTree>, cx: &VisualTestContext) -> TreeRow {
    let rows = cx.read(|cx| tree.read_with(cx, |tree, _| tree.rows().to_vec()));
    match rows.last() {
        Some(row @ TreeRow::Problem { .. }) => row.clone(),
        other => panic!("the problem file draws the tree's last row, not {other:?}"),
    }
}

fn badge_selector(row: &TreeRow) -> &'static str {
    Box::leak(format!("{}-badge", row.element_id()).into_boxed_str())
}

fn open_details_by_click(tree: &Entity<CollectionsTree>, cx: &mut VisualTestContext) {
    let row = problem_row(tree, cx);
    let badge = cx
        .debug_bounds(badge_selector(&row))
        .expect("the error badge is drawn on the row")
        .center();
    cx.simulate_click(badge, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(details_shown(cx), "clicking the badge opens the details");
}

fn details_shown(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(DETAILS_SELECTOR).is_some()
}

/// The open popover's (summary, detail, guidance).
fn details_text(
    tree: &Entity<CollectionsTree>,
    cx: &VisualTestContext,
) -> (String, String, String) {
    cx.read(|cx| {
        tree.read_with(cx, |tree, _| {
            let details = tree
                .problems
                .details
                .as_ref()
                .expect("the details popover is open");
            (
                details.summary.to_string(),
                details.detail.to_string(),
                details.guidance.to_string(),
            )
        })
    })
}

fn tree_focused(tree: &Entity<CollectionsTree>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| tree.focus_handle(cx).is_focused(window))
}

/// The badge's own focus handle: a mouse press focuses the focusable badge (no release,
/// so no click fires), and the window reports what it focused.
fn badge_focus_handle(tree: &Entity<CollectionsTree>, cx: &mut VisualTestContext) -> FocusHandle {
    let row = problem_row(tree, cx);
    let badge = cx
        .debug_bounds(badge_selector(&row))
        .expect("the error badge is drawn on the row")
        .center();
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: badge,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    });
    let handle = cx
        .update(|window, cx| window.focused(cx))
        .expect("pressing the badge focuses it");
    assert!(!tree_focused(tree, cx), "the badge has its own focus");
    // Back to the tree, as if the press never happened.
    cx.update(|window, cx| tree.focus_handle(cx).focus(window, cx));
    draw_window(cx);
    handle
}

/// Walk the window's tab stops from the tree with `Window::focus_next` (what a Tab
/// handler calls) until `target` has the keyboard: whether it is reachable.
fn reachable_by_tab_stops(
    tree: &Entity<CollectionsTree>,
    target: &FocusHandle,
    cx: &mut VisualTestContext,
) -> bool {
    cx.update(|window, cx| tree.focus_handle(cx).focus(window, cx));
    draw_window(cx);
    for _ in 0..8 {
        cx.update(|window, cx| window.focus_next(cx));
        draw_window(cx);
        if cx.update(|window, _| target.is_focused(window)) {
            return true;
        }
    }
    false
}

fn press_on_badge(badge: &FocusHandle, key: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.focus(badge, cx));
    draw_window(cx);
    press_key(cx, key);
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_invalid_json_details_name_the_line_the_parse_failed_at(cx: &mut TestAppContext) {
    let path = "collections/users-api/collection.json";
    let (tree, _root, cx) = open_tree(&[(path, BROKEN_COLLECTION)], cx);

    open_details_by_click(&tree, cx);
    let (summary, detail, guidance) = details_text(&tree, cx);
    assert_eq!(summary, "Invalid JSON");
    assert!(
        detail.starts_with(&format!("{path}:3 invalid JSON at line 3")),
        "the details name the file and the line the JSON breaks on: {detail}"
    );
    assert!(
        guidance.contains("Fix the JSON"),
        "the details say how to resolve it: {guidance}"
    );
}

#[gpui::test]
fn test_duplicate_id_details_name_the_file_that_kept_the_id(cx: &mut TestAppContext) {
    let kept = "collections/a-users/collection.json";
    let held_out = "collections/b-users/collection.json";
    let (tree, _root, cx) = open_tree(
        &[
            (kept, &collection(DUPLICATED_ID, "Users")),
            (held_out, &collection(DUPLICATED_ID, "Users copy")),
        ],
        cx,
    );

    open_details_by_click(&tree, cx);
    let (summary, detail, guidance) = details_text(&tree, cx);
    assert_eq!(summary, "Duplicate id");
    assert_eq!(
        detail,
        format!("{held_out} duplicate id {DUPLICATED_ID}: {kept} already carries it"),
        "a duplicate id names both files and no line"
    );
    assert!(
        guidance.contains("give one of the files its own id"),
        "the details say how to resolve it: {guidance}"
    );
}

#[gpui::test]
fn test_enter_or_space_on_the_focused_badge_opens_the_details(cx: &mut TestAppContext) {
    let (tree, _root, cx) = open_tree(
        &[("collections/users-api/collection.json", BROKEN_COLLECTION)],
        cx,
    );
    let badge = badge_focus_handle(&tree, cx);
    assert!(!details_shown(cx), "focusing the badge alone opens nothing");
    assert!(
        reachable_by_tab_stops(&tree, &badge, cx),
        "the badge is one of the window's tab stops"
    );

    press_on_badge(&badge, "enter", cx);
    assert!(
        details_shown(cx),
        "Enter on the focused badge opens the details"
    );

    press_key(cx, "escape");
    cx.run_until_parked();
    draw_window(cx);
    assert!(!details_shown(cx), "the details closed again");

    press_on_badge(&badge, "space", cx);
    assert!(
        details_shown(cx),
        "Space on the focused badge opens the details"
    );
}

#[gpui::test]
fn test_escape_closes_the_details_and_returns_focus_to_the_tree(cx: &mut TestAppContext) {
    let (tree, _root, cx) = open_tree(
        &[("collections/users-api/collection.json", BROKEN_COLLECTION)],
        cx,
    );
    open_details_by_click(&tree, cx);
    assert!(
        !tree_focused(&tree, cx),
        "the open details hold the keyboard"
    );

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    draw_window(cx);

    assert!(!details_shown(cx), "Escape closes the details");
    assert!(
        cx.read(|cx| tree.read_with(cx, |tree, _| tree.problems.details.is_none())),
        "the popover's state is cleared, not only hidden"
    );
    assert!(tree_focused(&tree, cx), "the keyboard is back on the tree");
}
