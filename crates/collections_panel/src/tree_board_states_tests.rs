//! The Collections boards' states (Figma page "04 Collections"): the toolbar stays above
//! both empty states, a filter with no hits offers "Clear filter", and a container row
//! carries its ⋯ row-menu button except while it is being renamed.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{Auth, Collection, ItemId};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use workspace_store::{Item, ItemBody, WorkspaceSnapshot};

use super::{CLEAR_FILTER_ID, CollectionsTree, FILTER_ID, NO_COLLECTIONS_ID, NO_MATCHES_ID};

fn collection(id: ItemId, name: &str) -> Item {
    Item {
        body: ItemBody::Collection(Collection {
            id,
            name: name.to_owned(),
            description: None,
            auth: Auth::Inherit,
            variables: Vec::new(),
            order: Vec::new(),
            children: Vec::new(),
            extra: BTreeMap::new(),
        }),
        dir: PathBuf::from("collections"),
        path: None,
    }
}

fn snapshot(root: PathBuf, items: Vec<Item>) -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        root,
        items: items
            .into_iter()
            .map(|item| (item.id().expect("fixture items carry ids"), item))
            .collect(),
        problems: Vec::new(),
        read_only: false,
    }
}

fn open(
    snapshot: WorkspaceSnapshot,
    cx: &mut TestAppContext,
) -> (Entity<CollectionsTree>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(text_input::init);
    let (tree, cx) =
        cx.add_window_view(move |window, cx| CollectionsTree::new_in_window(snapshot, window, cx));
    draw_window(cx);
    (tree, cx)
}

#[gpui::test]
fn test_an_empty_workspace_keeps_the_filter_and_new_above_its_message(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir is created");
    let (_tree, cx) = open(snapshot(directory.path().to_path_buf(), Vec::new()), cx);
    let toolbar = cx
        .debug_bounds(FILTER_ID)
        .expect("the filter renders over an empty workspace (board 11:364)");
    let message = cx
        .debug_bounds(NO_COLLECTIONS_ID)
        .expect("the empty-workspace message renders");
    assert!(
        toolbar.bottom() <= message.top(),
        "the toolbar sits above the empty state"
    );
}

#[gpui::test]
fn test_clear_filter_brings_the_rows_back_when_nothing_matches(cx: &mut TestAppContext) {
    let (tree, cx) = open(
        snapshot(
            PathBuf::from("fixtures/workspace"),
            vec![collection(ItemId::new(), "Commerce API")],
        ),
        cx,
    );
    let filter = cx
        .read(|cx| tree.read(cx).filter().cloned())
        .expect("the tree has a filter");
    filter.update(cx, |filter, cx| filter.set_text("invoices", cx));
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(NO_MATCHES_ID).is_some(),
        "no hits says so (board 11:292)"
    );
    assert!(
        cx.debug_bounds(FILTER_ID).is_some(),
        "the filter stays to edit"
    );
    let clear = cx
        .debug_bounds(CLEAR_FILTER_ID)
        .expect("Clear filter is offered");
    cx.simulate_click(clear.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.read(|cx| filter.read(cx).text().is_empty()),
        "Clear filter empties the field"
    );
    assert_eq!(
        cx.read(|cx| tree.read(cx).rows().len()),
        1,
        "the whole tree is back"
    );
    assert!(cx.debug_bounds(CLEAR_FILTER_ID).is_none());
}

#[gpui::test]
fn test_a_container_row_has_a_row_menu_button(cx: &mut TestAppContext) {
    let (tree, cx) = open(
        snapshot(
            PathBuf::from("fixtures/workspace"),
            vec![collection(ItemId::new(), "Commerce API")],
        ),
        cx,
    );
    let key = cx.read(|cx| {
        tree.read(cx)
            .rows()
            .first()
            .map(|row| row.element_id().to_string())
            .expect("one row")
    });
    assert!(
        cx.debug_bounds(Box::leak(format!("{key}-actions").into_boxed_str()))
            .is_some(),
        "the collection row carries its ⋯ button (board 11:125)"
    );
}
