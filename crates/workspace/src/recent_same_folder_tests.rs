//! Rows an older build recorded for one folder under two paths are listed once.

#![cfg(unix)]

use std::sync::{Arc, Mutex};

use storage::{LocalStore, RecentWorkspace};
use time::{Duration, OffsetDateTime};

use super::read_existing_workspaces;

#[test]
fn test_a_folder_recorded_under_a_symlink_and_its_real_path_is_listed_once_by_the_newer_row() {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let real = directory.path().join("real");
    std::fs::create_dir(&real).expect("the folder is created");
    let link = directory.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("the symlink is created");
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let now = OffsetDateTime::now_utc();
    for (path, opened_at) in [(&real, now - Duration::hours(1)), (&link, now)] {
        store
            .recent_workspaces()
            .insert(&RecentWorkspace {
                path: path.to_string_lossy().into_owned(),
                opened_at,
            })
            .expect("the recent entry is recorded");
    }
    let store = Arc::new(Mutex::new(store));

    let entries = read_existing_workspaces(&store).expect("the recent list reads");

    let paths: Vec<_> = entries.into_iter().map(|entry| entry.path).collect();
    assert_eq!(paths, vec![link]);
}
