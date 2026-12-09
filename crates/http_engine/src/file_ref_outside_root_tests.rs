//! References that point outside the workspace root: an absolute one to a file outside
//! the root is kept as written, and a relative one into a sibling directory whose name
//! merely starts with the root's name is still an escape.

use crate::{TransportError, resolve_file_ref};

#[test]
fn an_absolute_reference_outside_the_workspace_resolves_to_itself() {
    let parent = tempfile::tempdir().expect("a temp dir");
    let workspace_root = parent.path().join("workspace");
    let outside = parent.path().join("elsewhere");
    std::fs::create_dir_all(&workspace_root).expect("the workspace root");
    std::fs::create_dir_all(&outside).expect("the outside folder");
    let body_file = outside.join("body.json");
    std::fs::write(&body_file, b"{}").expect("the body file");

    let resolved = resolve_file_ref(&workspace_root, &body_file.to_string_lossy())
        .expect("an absolute reference to an existing file resolves");

    assert_eq!(resolved, body_file);
}

#[test]
fn a_sibling_whose_name_extends_the_roots_name_is_outside_the_root() {
    let parent = tempfile::tempdir().expect("a temp dir");
    let workspace_root = parent.path().join("api");
    // `api2` starts with `api` as a string, but is not inside `api`.
    let sibling = parent.path().join("api2");
    std::fs::create_dir_all(&workspace_root).expect("the workspace root");
    std::fs::create_dir_all(&sibling).expect("the sibling");
    std::fs::write(sibling.join("secret.json"), b"{}").expect("the sibling's file");

    let error = resolve_file_ref(&workspace_root, "../api2/secret.json")
        .expect_err("a reference into a sibling directory is an escape");

    assert!(
        matches!(error, TransportError::Io { .. }),
        "expected the escape to be refused, got {error:?}"
    );
}
