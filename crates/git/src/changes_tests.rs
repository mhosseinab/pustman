use std::path::{Path, PathBuf};

use smol::process::Command;
use tempfile::TempDir;

use crate::changes::{Change, ChangeKind, FileState, changes};

const REQUEST_PATH: &str = "collections/users-api/get-user.request.json";

/// Run one `git` command in `root`, returning whether it succeeded.
fn git_status(root: &Path, arguments: &[&str]) -> bool {
    smol::block_on(
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Pustman Test"])
            .args(["-c", "user.email=test@example.invalid"])
            .args(arguments)
            .output(),
    )
    .expect("git runs")
    .status
    .success()
}

fn git(root: &Path, arguments: &[&str]) {
    assert!(
        git_status(root, arguments),
        "git {arguments:?} must succeed"
    );
}

fn git_is_installed() -> bool {
    let installed = smol::block_on(Command::new("git").arg("--version").output()).is_ok();
    if !installed {
        println!("skipped: the git binary is not installed");
    }
    installed
}

fn request_json(name: &str) -> String {
    format!(
        "{{\n  \"type\": \"http\",\n  \"id\": \"01ARZ3NDEKTSV4RRFFQ69G5FB2\",\n  \"name\": \"{name}\",\n  \"method\": \"GET\",\n  \"url\": \"https://example.invalid/users/1\"\n}}\n"
    )
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("directories are created");
    }
    std::fs::write(path, contents).expect("the file is written");
}

/// A committed workspace repository holding one request item on `main`.
fn workspace_repository() -> TempDir {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let root = directory.path();
    git(root, &["init", "-b", "main"]);
    write(
        root,
        "pustman.json",
        "{\n  \"id\": \"01ARZ3NDEKTSV4RRFFQ69G5FAV\",\n  \"name\": \"Team\",\n  \"format_version\": \"1.0\"\n}\n",
    );
    write(
        root,
        "collections/users-api/collection.json",
        "{\n  \"id\": \"01ARZ3NDEKTSV4RRFFQ69G5FB0\",\n  \"name\": \"Users API\"\n}\n",
    );
    write(root, REQUEST_PATH, &request_json("Get user"));
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);
    directory
}

fn list(root: &Path) -> Vec<Change> {
    smol::block_on(changes(root))
        .expect("changes are read")
        .expect("the root is a repository")
}

fn find<'a>(changes: &'a [Change], path: &str) -> &'a Change {
    changes
        .iter()
        .find(|change| change.path == Path::new(path))
        .unwrap_or_else(|| panic!("{path} is listed in {changes:?}"))
}

#[test]
fn changes_lists_modified_item_by_request_name() {
    if !git_is_installed() {
        return;
    }
    let directory = workspace_repository();
    let root = directory.path();
    write(root, REQUEST_PATH, &request_json("Get user by id"));

    let changes = list(root);
    assert_eq!(changes.len(), 1, "{changes:?}");
    let change = find(&changes, REQUEST_PATH);
    assert_eq!(change.kind, ChangeKind::Modified);
    assert_eq!(change.name.as_deref(), Some("Get user by id"));
    assert_eq!(change.index, FileState::Unmodified);
    assert_eq!(change.worktree, FileState::Modified);
    assert!(!change.is_staged());

    git(root, &["add", REQUEST_PATH]);
    let staged = list(root);
    assert!(find(&staged, REQUEST_PATH).is_staged());
}

#[test]
fn untracked_and_deleted_items_are_listed() {
    if !git_is_installed() {
        return;
    }
    let directory = workspace_repository();
    let root = directory.path();
    std::fs::remove_file(root.join(REQUEST_PATH)).expect("the request is deleted");
    write(root, "protos/users.proto", "syntax = \"proto3\";\n");

    let changes = list(root);
    assert_eq!(changes.len(), 2, "{changes:?}");
    let deleted = find(&changes, REQUEST_PATH);
    assert_eq!(deleted.kind, ChangeKind::Deleted);
    assert_eq!(deleted.worktree, FileState::Deleted);
    let untracked = find(&changes, "protos/users.proto");
    assert_eq!(untracked.kind, ChangeKind::Untracked);
    assert_eq!(untracked.name, None);
}

#[test]
fn rename_reports_old_and_new_path() {
    if !git_is_installed() {
        return;
    }
    let directory = workspace_repository();
    let root = directory.path();
    let renamed = "collections/users-api/fetch-user.request.json";
    git(root, &["mv", REQUEST_PATH, renamed]);

    let changes = list(root);
    assert_eq!(changes.len(), 1, "{changes:?}");
    let change = find(&changes, renamed);
    assert_eq!(change.kind, ChangeKind::Renamed);
    assert_eq!(change.original_path, Some(PathBuf::from(REQUEST_PATH)));
    assert_eq!(change.index, FileState::Renamed);
    assert_eq!(change.name.as_deref(), Some("Get user"));
}

#[test]
fn conflict_markers_list_the_file_as_conflicted_not_skipped() {
    if !git_is_installed() {
        return;
    }
    let directory = workspace_repository();
    let root = directory.path();
    git(root, &["checkout", "-b", "feature"]);
    write(root, REQUEST_PATH, &request_json("Theirs"));
    git(root, &["commit", "-am", "theirs"]);
    git(root, &["checkout", "main"]);
    write(root, REQUEST_PATH, &request_json("Ours"));
    git(root, &["commit", "-am", "ours"]);
    assert!(
        !git_status(root, &["merge", "feature"]),
        "the merge conflicts"
    );

    let changes = list(root);
    let change = find(&changes, REQUEST_PATH);
    assert_eq!(change.kind, ChangeKind::Conflicted);
    assert_eq!(change.index, FileState::Unmerged);
    assert_eq!(change.name, None);
}

#[test]
fn paths_with_spaces_and_unicode_survive_nul_separation() {
    if !git_is_installed() {
        return;
    }
    let directory = workspace_repository();
    let root = directory.path();
    let path = "collections/users-api/get café user.request.json";
    write(
        root,
        path,
        &request_json("Café ünïcode").replace("FB2", "FB3"),
    );
    let plain = "notes/a file\twith tab.txt";
    write(root, plain, "notes\n");

    let changes = list(root);
    assert_eq!(changes.len(), 2, "{changes:?}");
    let item = find(&changes, path);
    assert_eq!(item.kind, ChangeKind::Untracked);
    assert_eq!(item.name.as_deref(), Some("Café ünïcode"));
    assert_eq!(find(&changes, plain).kind, ChangeKind::Untracked);
}
