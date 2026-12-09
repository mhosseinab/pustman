//! After the saved tabs could not be read, the window's own tabs are not written over
//! the stored set until the user changes them: the stored set may still be intact.

use std::sync::{Arc, Mutex};

use gpui::{App, Context, Entity, TestAppContext, VisualTestContext, Window};
use storage::{LocalStore, OpenTab};
use ui::prelude::*;
use ui::test_support::init_test;

use crate::item::Item;
use crate::restore::{ItemFactory, Restore, SAVE_DEBOUNCE};
use crate::{Workspace, init};

const WORKSPACE: &str = "workspace-under-test";

struct TestItem {
    id: String,
}

impl Render for TestItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child(Label::new(self.id.clone()))
    }
}

impl Item for TestItem {
    fn tab_title(&self, _cx: &App) -> SharedString {
        SharedString::from(self.id.clone())
    }

    fn persistent_id(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from(self.id.clone()))
    }
}

/// A window whose restore read failed (the schema is rolled back while it reads), with
/// the store working again — and holding the saved set `stored` — once it has.
fn window_after_a_failed_read<'a>(
    cx: &'a mut TestAppContext,
    stored: &str,
) -> (
    Entity<Workspace>,
    Entity<Restore>,
    Arc<Mutex<LocalStore>>,
    &'a mut VisualTestContext,
) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    store
        .migrate_down_to(0)
        .expect("the schema rolls back, so the read fails");
    let store = Arc::new(Mutex::new(store));
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let factory: ItemFactory = Arc::new(
        |item_id: &str, _draft: Option<String>, _window: &mut Window, cx: &mut App| {
            let item = cx.new(|_| TestItem {
                id: item_id.to_owned(),
            });
            Some(Box::new(item))
        },
    );
    let restore = cx.update(|window, cx| {
        Restore::attach(
            &workspace,
            Arc::clone(&store),
            WORKSPACE.to_owned(),
            factory,
            window,
            cx,
        )
    });
    cx.run_until_parked();
    {
        let mut store = store.lock().expect("the lock is free");
        store.migrate().expect("the schema migrates again");
        store
            .replace_workspace_tabs(
                WORKSPACE,
                &[OpenTab {
                    workspace_id: WORKSPACE.to_owned(),
                    position: 0,
                    item_id: stored.to_owned(),
                    pinned: false,
                    draft_json: None,
                }],
            )
            .expect("the stored set is written");
    }
    (workspace, restore, store, cx)
}

fn stored_items(store: &Mutex<LocalStore>) -> Vec<String> {
    store
        .lock()
        .expect("the lock is free")
        .open_tabs()
        .list(WORKSPACE)
        .expect("the stored tabs read")
        .into_iter()
        .map(|tab| tab.item_id)
        .collect()
}

#[gpui::test]
fn test_closing_an_untouched_window_after_a_failed_restore_read_keeps_the_stored_tabs(
    cx: &mut TestAppContext,
) {
    let (_workspace, _restore, store, cx) = window_after_a_failed_read(cx, "stored");

    assert!(
        cx.simulate_close(),
        "nothing changed, so nothing is flushed"
    );
    cx.run_until_parked();

    assert_eq!(stored_items(&store), vec![String::from("stored")]);
}

#[gpui::test]
fn test_a_tab_opened_after_a_failed_restore_read_is_still_saved(cx: &mut TestAppContext) {
    let (workspace, _restore, store, cx) = window_after_a_failed_read(cx, "stored");

    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            let pane = workspace.center_pane().clone();
            let item = cx.new(|_| TestItem {
                id: String::from("opened"),
            });
            pane.update(cx, |pane, cx| pane.add_tab_item(item, cx));
        });
    });
    cx.executor().advance_clock(SAVE_DEBOUNCE);
    cx.run_until_parked();

    assert_eq!(stored_items(&store), vec![String::from("opened")]);
}
