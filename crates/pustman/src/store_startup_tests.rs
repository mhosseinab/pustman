//! A local store that will not open at startup: the app still runs, on an in-memory
//! store that really works, and the user is told nothing is saved (AGENTS.md — errors
//! reach the user). The failing open is `StoreLocation::Unopenable`, a test-only seam.

use gpui::TestAppContext;
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use workspace::Workspace;

use crate::{AppStore, StartupProblems, StoreLocation, init_with_store};

const FALLBACK_MESSAGE: &str = "the local store could not be opened (the test store refuses to \
                                open); this session runs on an in-memory store, so nothing is saved";

#[gpui::test]
fn a_store_that_will_not_open_falls_back_to_memory_and_says_so(cx: &mut TestAppContext) {
    cx.update(|cx| init_with_store(cx, StoreLocation::Unopenable));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);

    let store = cx.read(|cx| {
        cx.try_global::<AppStore>()
            .map(|store| std::sync::Arc::clone(&store.0))
    });
    let Some(store) = store else {
        panic!("the app runs on a fallback store instead of none");
    };
    let readable = store
        .lock()
        .map(|store| store.history().search("default", "").is_ok())
        .unwrap_or(false);
    assert!(readable, "the fallback store is open and migrated");

    let selector: &'static str =
        Box::leak(toast_message_selector(FALLBACK_MESSAGE).into_boxed_str());
    assert!(
        cx.debug_bounds(selector).is_some(),
        "the user is told the session runs on an in-memory store"
    );
}
