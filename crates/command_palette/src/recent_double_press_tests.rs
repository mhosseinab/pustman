//! Two quick `OpenRecent` presses open the picker once: the second press replaces the
//! first one's read instead of toggling the picker open and then closed again.

use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use pustman_actions::workspace::OpenRecent;
use storage::{LocalStore, RecentWorkspace};
use time::OffsetDateTime;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use crate::picker::Picker;
use crate::recent::{RecentDelegate, RecentInputs};

#[gpui::test]
fn test_two_quick_open_recent_presses_leave_the_picker_open(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let folder = directory.path().join("recent-workspace");
    std::fs::create_dir(&folder).expect("the folder is created");

    cx.update(init_test);
    cx.update(|cx| {
        crate::init(cx);
        workspace::init(cx);
        let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
        store.migrate().expect("the store migrates");
        store
            .recent_workspaces()
            .insert(&RecentWorkspace {
                path: folder.to_string_lossy().into_owned(),
                opened_at: OffsetDateTime::now_utc(),
            })
            .expect("the recent row is recorded");
        crate::recent::install_inputs(
            cx,
            RecentInputs {
                store: Arc::new(Mutex::new(store)),
            },
        );
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);

    cx.update(|window, cx| {
        window.dispatch_action(Box::new(OpenRecent), cx);
        window.dispatch_action(Box::new(OpenRecent), cx);
    });
    cx.run_until_parked();
    draw_window(cx);

    let open = cx.read(|cx| {
        workspace.read_with(cx, |workspace, _| {
            workspace
                .modal_layer()
                .active_modal::<Picker<RecentDelegate>>()
                .is_some()
        })
    });
    assert!(open, "the picker is open after two quick presses");
}
