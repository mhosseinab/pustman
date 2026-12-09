//! The launch reopen when the most recent workspace folder was deleted: the entry is
//! dropped from the recent list and the next recent workspace opens instead, so the next
//! launch does not warn about the same folder again.

use std::path::Path;
use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use storage::{LocalStore, RecentWorkspace};
use time::{Duration, OffsetDateTime};
use ui::test_support::init_test;

use crate::workspace_open::{WorkspaceOpen, create_workspace};
use crate::{Workspace, init};

fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn record(store: &Mutex<LocalStore>, root: &Path, opened_at: OffsetDateTime) {
    let store = store.lock().expect("the lock is free");
    store
        .recent_workspaces()
        .insert(&RecentWorkspace {
            path: root.to_string_lossy().into_owned(),
            opened_at,
        })
        .expect("the recent entry is recorded");
}

#[gpui::test]
fn test_a_deleted_last_workspace_is_forgotten_and_the_next_recent_one_reopens(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let surviving = directory.path().join("surviving");
    create_workspace(&surviving, "Surviving").expect("the older workspace is created");
    let deleted = directory.path().join("deleted");
    let store = open_store();
    let now = OffsetDateTime::now_utc();
    record(&store, &surviving, now - Duration::hours(1));
    record(&store, &deleted, now);

    cx.update(init_test);
    cx.update(|cx| {
        init(cx);
        WorkspaceOpen::install_local_store(Arc::clone(&store), cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();

    let opened = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = cx.read(|cx| opened.read_with(cx, |opened, _| opened.root().map(Path::to_path_buf)));
    assert_eq!(
        root.as_deref(),
        Some(surviving.as_path()),
        "the next recent workspace reopens"
    );
    let recorded: Vec<String> = {
        let store = store.lock().expect("the lock is free");
        store
            .recent_workspaces()
            .list()
            .expect("the recent list reads")
            .into_iter()
            .map(|recent| recent.path)
            .collect()
    };
    assert_eq!(
        recorded,
        vec![surviving.to_string_lossy().into_owned()],
        "the deleted folder is no longer in the recent list"
    );
}
