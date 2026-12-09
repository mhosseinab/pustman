//! A problem row is a root-level leaf on the shared row frame: its error badge starts in
//! the same column a root-level request's method badge does.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{Auth, Body, HttpRequest, ItemId, Method, Request};
use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};
use workspace_store::{Item, ItemBody, ItemProblem, ItemProblemKind, WorkspaceSnapshot};

use crate::tree::{CollectionsTree, TreeRow};

/// A request no container claims: the tree draws it at the root.
fn root_request(id: ItemId) -> Item {
    Item {
        body: ItemBody::Request(Request::Http(HttpRequest {
            id,
            name: "Loose request".to_owned(),
            method: Method::from_token("GET").expect("GET is a method token"),
            url: "https://api.test/users".to_owned(),
            params: Vec::new(),
            path_variables: Vec::new(),
            headers: Vec::new(),
            body: Body::None,
            auth: Auth::Inherit,
            settings: None,
            examples: Vec::new(),
            extra: BTreeMap::new(),
        })),
        dir: PathBuf::from("collections"),
        path: Some(PathBuf::from("collections/loose-request.request.json")),
    }
}

/// `selector`'s drawn left edge.
fn left_edge(selector: String, cx: &mut gpui::VisualTestContext) -> gpui::Pixels {
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .origin
        .x
}

#[gpui::test]
fn a_problem_rows_error_badge_lines_up_with_a_root_requests_method_badge(cx: &mut TestAppContext) {
    let request_id = ItemId::new();
    let snapshot = WorkspaceSnapshot {
        root: PathBuf::from("fixtures/workspace"),
        items: BTreeMap::from([(request_id, root_request(request_id))]),
        problems: vec![ItemProblem {
            path: PathBuf::from("collections/broken.request.json"),
            kind: ItemProblemKind::InvalidJson { line: 3, col: 7 },
        }],
        read_only: false,
    };
    cx.update(init_test);
    let (tree, cx) = cx.add_window_view(|_window, cx| CollectionsTree::new(snapshot, cx));
    cx.run_until_parked();
    draw_window(cx);

    let rows = cx.read(|cx| tree.read_with(cx, |tree, _| tree.rows().to_vec()));
    let request_key = rows
        .iter()
        .find(|row| matches!(row, TreeRow::Request { .. }))
        .expect("the loose request draws a row")
        .element_id();
    let problem_key = rows
        .iter()
        .find(|row| matches!(row, TreeRow::Problem { .. }))
        .expect("the broken file draws a problem row")
        .element_id();

    let method = left_edge(format!("{request_key}-method"), cx);
    let badge = left_edge(format!("{problem_key}-badge"), cx);
    assert_eq!(
        badge, method,
        "the error badge starts in the method badge's column"
    );
}
