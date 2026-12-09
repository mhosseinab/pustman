//! A new snapshot that closes the problem-details popover hands the keyboard back to
//! the tree, rather than leaving focus on a popover that is gone.

use std::fs;

use gpui::{Focusable, Modifiers, TestAppContext};
use ui::test_support::{draw_window, init_test};

use super::DETAILS_SELECTOR;
use crate::tree::{CollectionsTree, TreeRow};

const WORKSPACE_FILE: &str = "{\n  \"id\": \"01ARZ3NDEKTSV4RRFFQ69G5FAV\",\n  \"name\": \"Conflicted workspace\",\n  \"format_version\": \"1.0\"\n}\n";

const CONFLICTED_COLLECTION: &str = r#"{
  "id": "01ARZ3NDEKTSV4RRFFQ69G5FB0",
  "name": "Users API",
<<<<<<< HEAD
  "description": "ours"
=======
  "description": "theirs"
>>>>>>> feature/users
}
"#;

#[gpui::test]
fn test_a_snapshot_that_closes_the_problem_details_returns_focus_to_the_tree(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("a scratch workspace");
    fs::write(root.path().join("pustman.json"), WORKSPACE_FILE).expect("the workspace file");
    fs::create_dir_all(root.path().join("collections/users-api"))
        .expect("the collection directory");
    fs::write(
        root.path().join("collections/users-api/collection.json"),
        CONFLICTED_COLLECTION,
    )
    .expect("the conflicted collection file");
    let snapshot = workspace_store::open(root.path()).expect("the scratch workspace opens");

    cx.update(init_test);
    let (tree, cx) = cx.add_window_view(|_window, cx| CollectionsTree::new(snapshot, cx));
    cx.run_until_parked();
    draw_window(cx);

    let rows = cx.read(|cx| tree.read_with(cx, |tree, _| tree.rows().to_vec()));
    let Some(problem @ TreeRow::Problem { .. }) = rows.last() else {
        panic!("the conflicted file draws the tree's last row as a problem");
    };
    let badge_selector: &'static str =
        Box::leak(format!("{}-badge", problem.element_id()).into_boxed_str());
    let badge = cx
        .debug_bounds(badge_selector)
        .expect("the error badge is drawn on the row")
        .center();
    cx.simulate_click(badge, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(DETAILS_SELECTOR).is_some(),
        "the details open"
    );

    let reread = workspace_store::open(root.path()).expect("the workspace reads again");
    cx.update(|_, cx| tree.update(cx, |tree, cx| tree.set_snapshot(reread, cx)));
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        cx.debug_bounds(DETAILS_SELECTOR).is_none(),
        "the details closed"
    );
    let tree_focused = cx.update(|window, cx| tree.focus_handle(cx).is_focused(window));
    assert!(tree_focused, "the keyboard is back on the tree");
}
