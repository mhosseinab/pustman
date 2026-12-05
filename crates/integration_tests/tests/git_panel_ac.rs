//! The Git AC (REQ-COLLAB-04): review, commit, push, pull and branch through the
//! `git` crate's own commands — the ones the Git panel runs — against two clones of one
//! local bare remote. The panel's change list is `git::changes` and its field diff is
//! `git::item_diff`; the workspace tree is `workspace_store::open`, whose problems are
//! what the tree draws as error badges (REQ-COLLAB-02).
//!
//! The fixture's own `git` calls (clone, config, the manual merge) are isolated from the
//! developer's git configuration and run through `smol::process` (AGENTS.md).

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use api_model::{Auth, Collection, HttpRequest, ItemId, Method, Request, SecretValues};
use git::{ChangeKind, DiffBase, DiffContent, FieldValues, GitError};
use smol::process::Command;
use workspace_store::{Item, ItemBody, ItemProblemKind};

const REQUEST_NAME: &str = "List orders";
const OLD_URL: &str = "https://api.example.test/orders";
const NEW_URL: &str = "https://api.example.test/v2/orders";

/// A bare remote and the scratch directory holding it and its clones.
struct Remote {
    scratch: tempfile::TempDir,
    /// The request's file, relative to a clone's root.
    request_file: PathBuf,
}

impl Remote {
    fn clone_as(&self, name: &str) -> PathBuf {
        run_git(
            self.scratch.path(),
            &["clone", "--quiet", "origin.git", name],
        );
        let root = self.scratch.path().join(name);
        configure(&root, name);
        root
    }
}

/// A bare remote seeded (through clone "seed") with a workspace holding collection
/// "Orders" and its request `REQUEST_NAME` at `OLD_URL`.
fn remote() -> Remote {
    let scratch = tempfile::tempdir().expect("the scratch directory opens");
    run_git(
        scratch.path(),
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            "origin.git",
        ],
    );
    run_git(scratch.path(), &["clone", "--quiet", "origin.git", "seed"]);
    let root = scratch.path().join("seed");
    configure(&root, "seed");
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Git AC workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let request = Request::Http(HttpRequest {
        id: ItemId::new(),
        name: REQUEST_NAME.to_string(),
        method: Method::Get,
        url: OLD_URL.to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: api_model::Body::None,
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    });
    let collection = Collection {
        id: ItemId::new(),
        name: "Orders".to_string(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: vec![request.id().expect("the request has an id")],
        children: Vec::new(),
        extra: BTreeMap::new(),
    };
    let collection_file = workspace_store::save_item(
        &root,
        &Item {
            body: ItemBody::Collection(collection),
            dir: PathBuf::from("collections"),
            path: None,
        },
    )
    .expect("the collection is written");
    let collection_dir = collection_file
        .parent()
        .expect("a collection file lives in its own directory")
        .to_path_buf();
    let request_file = workspace_store::save_item(
        &root,
        &Item {
            body: ItemBody::Request(request),
            dir: collection_dir,
            path: None,
        },
    )
    .expect("the request is written");
    run_git(&root, &["add", "--all"]);
    run_git(&root, &["commit", "--quiet", "-m", "Initial workspace"]);
    run_git(&root, &["push", "--quiet", "-u", "origin", "main"]);
    Remote {
        scratch,
        request_file,
    }
}

/// The request's URL as the workspace tree at `root` reads it.
fn tree_url(root: &Path) -> String {
    let snapshot = workspace_store::open(root).expect("the workspace opens");
    snapshot
        .items
        .values()
        .find_map(|item| match &item.body {
            ItemBody::Request(Request::Http(request)) if request.name == REQUEST_NAME => {
                Some(request.url.clone())
            }
            _ => None,
        })
        .expect("the tree holds the request")
}

/// Change the request's URL in the workspace at `root`, as the app's save does.
fn edit_url(root: &Path, url: &str) {
    let snapshot = workspace_store::open(root).expect("the workspace opens");
    let mut item = snapshot
        .items
        .values()
        .find(|item| item.name() == REQUEST_NAME)
        .cloned()
        .expect("the tree holds the request");
    if let ItemBody::Request(Request::Http(request)) = &mut item.body {
        request.url = url.to_string();
    }
    workspace_store::save_item(root, &item).expect("the edit saves");
}

/// Stage `file` and commit it, through the panel's commands.
fn commit_file(root: &Path, file: &Path, message: &str) {
    smol::block_on(git::stage(root, &[file.to_path_buf()])).expect("the file stages");
    smol::block_on(git::commit(root, message)).expect("the commit lands");
}

#[test]
fn git_panel_two_users_ac() {
    let remote = remote();
    let root_a = remote.clone_as("team-a");
    let root_b = remote.clone_as("team-b");

    edit_url(&root_a, NEW_URL);

    // Review: the panel lists the request by name, and its diff names the URL field.
    let changes = smol::block_on(git::changes(&root_a))
        .expect("changes read")
        .expect("team-a is a repository");
    let change = changes
        .iter()
        .find(|change| change.path == remote.request_file)
        .expect("the edited request is listed");
    assert_eq!(change.name.as_deref(), Some(REQUEST_NAME));
    assert_eq!(change.kind, ChangeKind::Modified);
    let diff = smol::block_on(git::item_diff(
        &root_a,
        &remote.request_file,
        DiffBase::Head,
        &SecretValues::new(),
    ))
    .expect("the diff reads")
    .expect("team-a is a repository");
    let DiffContent::Fields(fields) = diff.content else {
        panic!("both sides parse, so the diff is by field");
    };
    let url = fields
        .iter()
        .find(|field| field.field == "url")
        .expect("the URL field is in the diff");
    assert_eq!(
        url.values,
        FieldValues::Value {
            old: Some(OLD_URL.to_string()),
            new: Some(NEW_URL.to_string()),
        }
    );

    // Commit and push from A; B pulls and its workspace shows the new URL.
    commit_file(&root_a, &remote.request_file, "Move orders to v2");
    smol::block_on(git::push(&root_a)).expect("A pushes");
    assert_eq!(tree_url(&root_b), OLD_URL);
    smol::block_on(git::pull(&root_b)).expect("B pulls");
    assert_eq!(tree_url(&root_b), NEW_URL, "B's tree shows A's URL");
}

#[test]
fn git_branch_ac() {
    let remote = remote();
    let root = remote.clone_as("team-a");

    smol::block_on(git::create_branch(&root, "feature/v2")).expect("the branch is created");
    let branches = smol::block_on(git::branches(&root)).expect("branches read");
    assert!(
        branches
            .iter()
            .any(|branch| branch.name == "feature/v2" && branch.is_head),
        "the new branch is checked out: {branches:?}"
    );

    edit_url(&root, NEW_URL);
    commit_file(&root, &remote.request_file, "Move orders to v2");
    assert_eq!(tree_url(&root), NEW_URL);

    smol::block_on(git::switch_branch(&root, "main")).expect("main checks out");
    assert_eq!(tree_url(&root), OLD_URL, "the tree shows the main version");
    smol::block_on(git::switch_branch(&root, "feature/v2")).expect("the branch checks out");
    assert_eq!(tree_url(&root), NEW_URL, "the branch keeps its commit");
}

#[test]
fn git_conflict_ac() {
    let remote = remote();
    let root_a = remote.clone_as("team-a");
    let root_b = remote.clone_as("team-b");

    edit_url(&root_a, NEW_URL);
    commit_file(&root_a, &remote.request_file, "A: v2");
    smol::block_on(git::push(&root_a)).expect("A pushes");

    edit_url(&root_b, "https://api.example.test/v3/orders");
    commit_file(&root_b, &remote.request_file, "B: v3");

    // B's pull is fast-forward only: the divergence is refused with a named error.
    let error = smol::block_on(git::pull(&root_b)).expect_err("a diverged pull is refused");
    match &error {
        GitError::NeedsMerge { branch } => assert_eq!(branch, "main"),
        other => panic!("expected NeedsMerge, got {other:?}"),
    }
    assert!(
        error.to_string().contains("main"),
        "the error names the branch"
    );
    assert_eq!(
        tree_url(&root_b),
        "https://api.example.test/v3/orders",
        "a refused pull leaves B's work alone"
    );

    // The user merges by hand; git leaves conflict markers in the request file.
    let merge =
        smol::block_on(git_command(&root_b, &["merge", "--no-edit", "origin/main"]).output())
            .expect("git runs");
    assert!(!merge.status.success(), "the edits conflict");
    let text = std::fs::read_to_string(root_b.join(&remote.request_file)).expect("the file reads");
    assert!(text.contains("<<<<<<< "), "the file carries markers");

    // The tree shows the file with the error badge, and the panel lists it as conflicted.
    let snapshot = workspace_store::open(&root_b).expect("the workspace still opens");
    assert!(
        snapshot
            .problems
            .iter()
            .any(|problem| problem.path == remote.request_file
                && problem.kind == ItemProblemKind::ConflictMarkers),
        "the conflicted file is a problem: {:?}",
        snapshot.problems
    );
    let changes = smol::block_on(git::changes(&root_b))
        .expect("changes read")
        .expect("team-b is a repository");
    let change = changes
        .iter()
        .find(|change| change.path == remote.request_file)
        .expect("the conflicted request is listed");
    assert_eq!(change.kind, ChangeKind::Conflicted);
}

/// Give the clone its own identity, and keep any user-level signing out of the commits
/// the `git` crate makes in it.
fn configure(root: &Path, name: &str) {
    run_git(root, &["config", "user.name", name]);
    run_git(root, &["config", "user.email", "team@example.test"]);
    run_git(root, &["config", "commit.gpgsign", "false"]);
    run_git(root, &["config", "core.hooksPath", "/dev/null"]);
}

/// Run one `git` command in `root`, answering its stdout; the test fails naming the
/// command and git's stderr when it does not succeed.
fn run_git(root: &Path, args: &[&str]) -> String {
    let output = smol::block_on(git_command(root, args).output()).expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git answers in UTF-8")
}

/// The fixture's `git` command for `root`, isolated from the developer's configuration
/// (the same hygiene as `sharing.rs`).
fn git_command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(root);
    command.arg("-c").arg("commit.gpgsign=false");
    command.arg("-c").arg("protocol.file.allow=always");
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(variable);
    }
    command.env(
        "GIT_CONFIG_GLOBAL",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
    );
    command.env("GIT_CONFIG_NOSYSTEM", "1");
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.env("LC_ALL", "C");
    command.args(args);
    command
}
