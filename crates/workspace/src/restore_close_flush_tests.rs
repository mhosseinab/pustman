//! The closing flush runs in its own task slot, so a save started mid-close cannot drop
//! it and strand the close; and when the store keeps refusing the closing write, the
//! second close goes ahead without it instead of trapping the window.

use std::sync::{Arc, Mutex};

use gpui::{App, Context, Entity, TestAppContext, VisualTestContext, Window};
use storage::LocalStore;
use ui::prelude::*;
use ui::test_support::init_test;

use crate::item::Item;
use crate::restore::{ItemFactory, Restore};
use crate::{Workspace, init};

const WORKSPACE: &str = "workspace-under-test";

fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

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

fn attached_window<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
) -> (
    Entity<Workspace>,
    Entity<Restore>,
    &'a mut VisualTestContext,
) {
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
            Arc::clone(store),
            WORKSPACE.to_owned(),
            factory,
            window,
            cx,
        )
    });
    cx.run_until_parked();
    (workspace, restore, cx)
}

fn add_tab(workspace: &Entity<Workspace>, id: &str, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            let pane = workspace.center_pane().clone();
            let item = cx.new(|_| TestItem { id: id.to_owned() });
            pane.update(cx, |pane, cx| pane.add_tab_item(item, cx));
        });
    });
}

#[gpui::test]
fn test_an_autosave_during_the_close_flush_does_not_strand_the_close(cx: &mut TestAppContext) {
    let store = open_store();
    let (workspace, restore, cx) = attached_window(cx, &store);
    add_tab(&workspace, "one", cx);

    assert!(!cx.simulate_close(), "the close waits for its flush");
    // An autosave tick lands before the flush finished.
    add_tab(&workspace, "two", cx);
    cx.update(|_, cx| restore.update(cx, |restore, cx| restore.save_now(cx)));
    cx.run_until_parked();

    assert_eq!(
        cx.windows().len(),
        0,
        "the close flush still landed and closed the window"
    );
}

#[gpui::test]
fn test_a_second_close_after_a_failed_close_write_closes_the_window(cx: &mut TestAppContext) {
    let store = open_store();
    let (workspace, _restore, cx) = attached_window(cx, &store);
    add_tab(&workspace, "one", cx);
    store
        .lock()
        .expect("the lock is free")
        .migrate_down_to(0)
        .expect("the schema rolls back, so every write fails");

    assert!(!cx.simulate_close(), "the first close waits for its flush");
    cx.run_until_parked();
    assert_eq!(
        cx.windows().len(),
        1,
        "a failed close write keeps the window"
    );

    assert!(
        cx.simulate_close(),
        "the second close goes ahead without the write"
    );
}
