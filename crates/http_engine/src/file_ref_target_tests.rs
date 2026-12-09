//! A body file reference must name a file: an empty reference, a folder and an
//! unreadable path are refused before the send, by what is wrong (REQ-HTTP-05).

use crate::{TransportError, resolve_file_ref};

fn detail(error: TransportError) -> String {
    match error {
        TransportError::Io { detail } => detail,
        other => panic!("expected an Io error, got {other:?}"),
    }
}

#[test]
fn test_an_empty_reference_is_refused_instead_of_naming_the_workspace_root() {
    let root = tempfile::tempdir().expect("a temp dir");
    for reference in ["", "  "] {
        let message = detail(resolve_file_ref(root.path(), reference).expect_err(reference));
        assert!(message.contains("no file"), "{message}");
    }
}

#[test]
fn test_a_folder_is_refused_relative_or_absolute() {
    let root = tempfile::tempdir().expect("a temp dir");
    let folder = root.path().join("fixtures");
    std::fs::create_dir(&folder).expect("a folder");

    let relative = detail(resolve_file_ref(root.path(), "fixtures").expect_err("relative"));
    assert!(relative.contains("folder"), "{relative}");
    let absolute =
        detail(resolve_file_ref(root.path(), &folder.to_string_lossy()).expect_err("absolute"));
    assert!(absolute.contains("folder"), "{absolute}");
}

#[test]
fn test_a_missing_absolute_file_is_still_file_not_found() {
    let root = tempfile::tempdir().expect("a temp dir");
    let missing = root.path().join("missing.bin");
    let error = resolve_file_ref(root.path(), &missing.to_string_lossy()).expect_err("missing");
    assert_eq!(
        error,
        TransportError::FileNotFound {
            path: missing.to_string_lossy().into_owned()
        }
    );
}

#[cfg(unix)]
#[test]
fn test_an_unreadable_absolute_file_is_not_reported_as_missing() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("a temp dir");
    let locked = root.path().join("locked");
    std::fs::create_dir(&locked).expect("a folder");
    let file = locked.join("body.bin");
    std::fs::write(&file, b"x").expect("a file");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    // Root ignores the directory mode; there is nothing to observe then.
    let running_as_root = std::fs::metadata(&file).is_ok();

    let outcome = resolve_file_ref(root.path(), &file.to_string_lossy());

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    if !running_as_root {
        let message = detail(outcome.expect_err("unreadable"));
        assert!(message.contains("permission denied"), "{message}");
        assert!(!message.contains("body.bin"), "{message}");
    }
}
