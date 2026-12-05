//! The in-pane split sizes and dock sizes persist: a resized sidebar and a moved
//! request/response split come back in the next session, and layouts saved before the
//! splits existed still parse.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{App, Entity, TestAppContext, VisualTestContext, Window};
use storage::LocalStore;
use ui::test_support::init_test;

use super::{ItemFactory, LayoutDocument, Restore, SAVE_DEBOUNCE};
use crate::{PaneSplits, Workspace, init};

const WORKSPACE: &str = "workspace-under-test";

fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn attach(
    workspace: &Entity<Workspace>,
    store: &Arc<Mutex<LocalStore>>,
    cx: &mut VisualTestContext,
) -> Entity<Restore> {
    let factory: ItemFactory =
        Arc::new(|_: &str, _: Option<String>, _: &mut Window, _: &mut App| None);
    cx.update(|window, cx| {
        Restore::attach(
            workspace,
            Arc::clone(store),
            WORKSPACE.to_owned(),
            factory,
            window,
            cx,
        )
    })
}

fn settle(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(SAVE_DEBOUNCE + Duration::from_millis(100));
    cx.run_until_parked();
}

#[gpui::test]
fn test_split_and_dock_sizes_restore_in_the_next_session(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(init);
    let store = open_store();
    let (first, cx) = cx.add_window_view(Workspace::new);
    let _first_session = attach(&first, &store, cx);
    settle(cx);
    cx.update(|_, cx| {
        PaneSplits::set(
            PaneSplits {
                request_response: 0.7,
                query_variables: 0.3,
            },
            cx,
        );
        first.update(cx, |workspace, cx| {
            workspace
                .left_dock()
                .update(cx, |dock, cx| dock.set_size_px(320., cx));
        });
    });
    settle(cx);

    // A new session: the global starts over at its defaults.
    cx.update(|_, cx| PaneSplits::set(PaneSplits::default(), cx));
    let (reopened, cx) = cx.add_window_view(Workspace::new);
    let _second_session = attach(&reopened, &store, cx);
    settle(cx);

    let splits = cx.update(|_, cx| PaneSplits::get(cx));
    assert!((splits.request_response - 0.7).abs() < 1e-6);
    assert!((splits.query_variables - 0.3).abs() < 1e-6);
    let sidebar = cx.read(|cx| reopened.read(cx).left_dock().read(cx).size_px());
    assert_eq!(sidebar, 320.);
}

#[gpui::test]
fn test_a_saved_split_outside_the_clamp_restores_clamped(cx: &mut TestAppContext) {
    cx.update(|cx| {
        PaneSplits::set(
            PaneSplits {
                request_response: 0.01,
                query_variables: 5.0,
            },
            cx,
        );
        let splits = PaneSplits::get(cx);
        assert_eq!(splits.request_response, 0.2);
        assert_eq!(splits.query_variables, 0.8);
    });
}

#[gpui::test]
fn test_a_layout_saved_before_pane_splits_existed_still_parses() {
    let old = r#"{"left_dock":{"is_open":true,"size_px":248.0},"bottom_dock":{"is_open":true,"size_px":200.0},"active_item_id":null}"#;
    let layout: LayoutDocument =
        serde_json::from_str(old).expect("an older layout document still parses");
    assert!(layout.pane_splits.is_none());
}
