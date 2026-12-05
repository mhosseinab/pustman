//! The load-error state (board "History — load error", 21:6437): the fixed message under
//! the header, Clear all disabled, and the "Try again" recovery action (approved design
//! fill-in) that re-reads the history.

use std::sync::{Arc, Mutex};

use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use storage::LocalStore;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{HistoryList, TRY_AGAIN_ID};

const WORKSPACE: &str = "workspace-under-test";

/// Open the panel over `store` the way the shell does and let its first read land.
fn open_history_panel(
    store: Arc<Mutex<LocalStore>>,
    cx: &mut TestAppContext,
) -> (Entity<HistoryList>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| {
        let panel = cx.new(|cx| HistoryList::new(Arc::clone(&store), WORKSPACE, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
        });
        panel
    });
    draw_window(cx);
    cx.run_until_parked();
    (panel, cx)
}

#[gpui::test]
fn test_unreadable_history_offers_try_again_which_rereads_the_store(cx: &mut TestAppContext) {
    // An unmigrated store has no history table: every read fails.
    let store = Arc::new(Mutex::new(
        LocalStore::open_in_memory().expect("the in-memory store opens"),
    ));
    let (panel, cx) = open_history_panel(Arc::clone(&store), cx);

    let error = cx.read(|cx| panel.read_with(cx, |panel, _| panel.error.clone()));
    assert_eq!(
        error.as_deref(),
        Some("The request history could not be loaded")
    );
    let try_again = cx
        .debug_bounds(TRY_AGAIN_ID)
        .expect("the load error offers a Try again action");

    store
        .lock()
        .expect("the lock is free")
        .migrate()
        .expect("the schema migrates");
    cx.simulate_click(try_again.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    let error = cx.read(|cx| panel.read_with(cx, |panel, _| panel.error.clone()));
    assert_eq!(error, None, "Try again re-reads and clears the error");
    assert!(
        cx.debug_bounds(TRY_AGAIN_ID).is_none(),
        "the recovery action leaves once the read succeeds"
    );
    assert!(
        cx.debug_bounds("history-empty-state-title").is_some(),
        "the readable, empty history shows its empty state"
    );
}
