//! One folder is one recent entry however it was opened: through a symlink or with a
//! trailing separator, the older row naming the same folder is replaced.

#![cfg(unix)]

use std::path::Path;
use std::sync::Mutex;

use storage::{LocalStore, RecentWorkspace};
use time::OffsetDateTime;

use super::record_recent;

fn open_store() -> Mutex<LocalStore> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Mutex::new(store)
}

fn recorded(store: &Mutex<LocalStore>) -> Vec<String> {
    let store = store.lock().expect("the lock is free");
    let mut paths: Vec<String> = store
        .recent_workspaces()
        .list()
        .expect("the recent list reads")
        .into_iter()
        .map(|recent| recent.path)
        .collect();
    paths.sort();
    paths
}

fn insert(store: &Mutex<LocalStore>, path: &Path) {
    let store = store.lock().expect("the lock is free");
    store
        .recent_workspaces()
        .insert(&RecentWorkspace {
            path: path.to_string_lossy().into_owned(),
            opened_at: OffsetDateTime::now_utc(),
        })
        .expect("the recent entry is recorded");
}

#[test]
fn test_opening_a_folder_through_a_symlink_replaces_its_older_recent_row() {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let real = directory.path().join("real");
    std::fs::create_dir(&real).expect("the folder is created");
    let link = directory.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("the symlink is created");
    let store = open_store();
    insert(&store, &real);

    assert!(record_recent(&link, Some(&store)), "the open is recorded");

    assert_eq!(recorded(&store), vec![link.to_string_lossy().into_owned()]);
}

#[test]
fn test_opening_a_folder_with_a_trailing_separator_replaces_its_older_recent_row() {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let folder = directory.path().join("folder");
    std::fs::create_dir(&folder).expect("the folder is created");
    let with_separator = Path::new(&format!("{}/", folder.display())).to_path_buf();
    let store = open_store();
    insert(&store, &with_separator);

    assert!(record_recent(&folder, Some(&store)), "the open is recorded");

    assert_eq!(
        recorded(&store),
        vec![folder.to_string_lossy().into_owned()]
    );
}

#[test]
fn test_recording_a_folder_keeps_the_rows_of_other_folders() {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let first = directory.path().join("first");
    let second = directory.path().join("second");
    std::fs::create_dir(&first).expect("the folder is created");
    std::fs::create_dir(&second).expect("the folder is created");
    let store = open_store();
    insert(&store, &first);

    assert!(record_recent(&second, Some(&store)), "the open is recorded");

    assert_eq!(
        recorded(&store),
        vec![
            first.to_string_lossy().into_owned(),
            second.to_string_lossy().into_owned()
        ]
    );
}
