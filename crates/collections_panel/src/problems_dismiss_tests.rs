//! The problem-details popover goes away when the user clicks elsewhere, and a click on
//! the badge that opened it closes it instead of reopening it.

use std::fs;

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};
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

fn click(cx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>) {
    cx.simulate_click(position, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn details_shown(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(DETAILS_SELECTOR).is_some()
}

#[gpui::test]
fn test_problem_details_close_on_click_outside(cx: &mut TestAppContext) {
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
    let badge_bounds = cx
        .debug_bounds(badge_selector)
        .expect("the error badge is drawn on the row");
    let badge = badge_bounds.center();
    // The details open at the press, covering the badge from its center down and right:
    // a second click on the badge lands on its top-left corner, still uncovered.
    let badge_corner = badge_bounds.origin + point(px(2.), px(2.));

    click(cx, badge);
    assert!(details_shown(cx), "clicking the badge opens the details");

    let window_size = cx.update(|window, _| window.viewport_size());
    click(
        cx,
        point(window_size.width - px(4.), window_size.height - px(4.)),
    );
    assert!(!details_shown(cx), "a click outside closes the details");

    click(cx, badge);
    assert!(details_shown(cx), "the badge reopens the details");
    click(cx, badge_corner);
    assert!(
        !details_shown(cx),
        "a click on the badge of open details closes them and leaves them closed"
    );
}
