//! `write_workspace_file` keeps non-item workspace files (imported `.proto`s) inside the
//! workspace root.
#![cfg(unix)]

use std::path::Path;
use workspace_store::{read_workspace_file, write_workspace_file};

#[test]
fn test_a_plain_relative_path_is_written_and_its_folders_created() {
    let root = tempfile::tempdir().expect("root");
    write_workspace_file(root.path(), Path::new("protos/a/x.proto"), b"syntax").expect("write");
    assert_eq!(
        std::fs::read(root.path().join("protos/a/x.proto")).expect("read"),
        b"syntax"
    );
    assert_eq!(
        read_workspace_file(root.path(), Path::new("protos/a/x.proto")).expect("read"),
        Some(b"syntax".to_vec())
    );
    assert_eq!(
        read_workspace_file(root.path(), Path::new("protos/missing.proto")).expect("read"),
        None
    );
}

#[test]
fn test_a_symlinked_protos_folder_is_refused_and_nothing_lands_outside() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    std::os::unix::fs::symlink(outside.path(), root.path().join("protos")).expect("link");
    assert!(write_workspace_file(root.path(), Path::new("protos/x.proto"), b"evil").is_err());
    assert!(read_workspace_file(root.path(), Path::new("protos/x.proto")).is_err());
    assert!(!outside.path().join("x.proto").exists());
}

#[test]
fn test_a_symlinked_subfolder_is_refused_and_nothing_lands_outside() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    std::fs::create_dir_all(root.path().join("protos")).expect("protos");
    std::os::unix::fs::symlink(outside.path(), root.path().join("protos/sub")).expect("link");
    assert!(write_workspace_file(root.path(), Path::new("protos/sub/x.proto"), b"evil").is_err());
    assert!(!outside.path().join("x.proto").exists());
}

#[test]
fn test_a_path_with_parent_or_absolute_parts_is_refused() {
    let root = tempfile::tempdir().expect("root");
    assert!(write_workspace_file(root.path(), Path::new("protos/../../x.proto"), b"x").is_err());
    assert!(write_workspace_file(root.path(), Path::new("/tmp/x.proto"), b"x").is_err());
}
