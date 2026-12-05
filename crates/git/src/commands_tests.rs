use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use smol::process::Command;
use tempfile::TempDir;

use crate::commands::{Branch, Runner};
use crate::status::GitError;

/// A sandbox: an empty global/system git config and a fixed identity, so tests never read
/// the user's git config or reach a credential helper or askpass program.
struct Sandbox {
    directory: TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("a temporary directory");
        std::fs::write(directory.path().join("empty.gitconfig"), "")
            .expect("the empty config is written");
        Self { directory }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn environment(&self) -> Vec<(OsString, OsString)> {
        let empty = self.path("empty.gitconfig").into_os_string();
        let mut environment: Vec<(OsString, OsString)> = std::env::vars_os()
            .filter(|(key, _)| {
                !matches!(
                    key.to_str(),
                    Some("GIT_ASKPASS" | "SSH_ASKPASS" | "GIT_CONFIG_PARAMETERS")
                )
            })
            .collect();
        environment.extend([
            ("GIT_CONFIG_GLOBAL".into(), empty.clone()),
            ("GIT_CONFIG_SYSTEM".into(), empty),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_AUTHOR_NAME".into(), "Pustman Test".into()),
            ("GIT_AUTHOR_EMAIL".into(), "test@example.invalid".into()),
            ("GIT_COMMITTER_NAME".into(), "Pustman Test".into()),
            ("GIT_COMMITTER_EMAIL".into(), "test@example.invalid".into()),
        ]);
        environment
    }

    fn runner(&self, root: &Path) -> Runner {
        Runner::new(root, self.environment())
    }

    /// Run a setup `git` command in `root`; it must succeed.
    fn git(&self, root: &Path, arguments: &[&str]) -> String {
        let output = smol::block_on(
            Command::new("git")
                .envs(self.environment())
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output(),
        )
        .expect("git is installed for these tests");
        assert!(
            output.status.success(),
            "git {arguments:?} must succeed in setup: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).to_string()
    }

    /// A repository on `main` with one committed file.
    fn repository(&self, name: &str) -> PathBuf {
        let root = self.path(name);
        std::fs::create_dir(&root).expect("the repository directory is created");
        self.git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a.txt"), "one").expect("a.txt is written");
        self.git(&root, &["add", "a.txt"]);
        self.git(&root, &["commit", "-q", "-m", "initial"]);
        root
    }

    /// A bare remote plus a clone of it holding one pushed commit on `main`.
    fn bare_and_clone(&self) -> (PathBuf, PathBuf) {
        let bare = self.path("remote.git");
        self.git(
            self.directory.path(),
            &["init", "-q", "--bare", "-b", "main", "remote.git"],
        );
        let first = self.repository("first");
        self.git(
            &first,
            &[
                "remote",
                "add",
                "origin",
                bare.to_str().expect("a UTF-8 path"),
            ],
        );
        (bare, first)
    }
}

fn porcelain(sandbox: &Sandbox, root: &Path) -> String {
    sandbox.git(root, &["status", "--porcelain"])
}

#[test]
fn stage_and_commit_only_selected_paths() {
    let sandbox = Sandbox::new();
    let root = sandbox.repository("repo");
    std::fs::write(root.join("a.txt"), "changed").expect("a.txt is modified");
    std::fs::write(root.join("b.txt"), "new").expect("b.txt is written");
    std::fs::write(root.join("c.txt"), "other").expect("c.txt is written");
    let runner = sandbox.runner(&root);

    smol::block_on(runner.stage(&[PathBuf::from("b.txt"), PathBuf::from("c.txt")]))
        .expect("the selected paths are staged");
    smol::block_on(runner.unstage(&[PathBuf::from("c.txt")])).expect("c.txt is unstaged");
    smol::block_on(runner.commit("add b")).expect("the commit succeeds");

    let committed = sandbox.git(&root, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(
        committed.trim(),
        "b.txt",
        "only the staged path is committed"
    );
    let remaining = porcelain(&sandbox, &root);
    assert!(
        remaining.contains(" M a.txt") && remaining.contains("?? c.txt"),
        "unselected changes stay in the working tree: {remaining}"
    );
}

#[test]
fn commit_with_empty_message_is_refused() {
    let sandbox = Sandbox::new();
    let root = sandbox.repository("repo");
    std::fs::write(root.join("b.txt"), "new").expect("b.txt is written");
    let runner = sandbox.runner(&root);
    smol::block_on(runner.stage(&[PathBuf::from("b.txt")])).expect("b.txt is staged");

    let result = smol::block_on(runner.commit("  \n "));

    assert!(
        matches!(result, Err(GitError::Run { .. })),
        "a blank message is an error: {result:?}"
    );
    let count = sandbox.git(&root, &["rev-list", "--count", "HEAD"]);
    assert_eq!(count.trim(), "1", "no commit is created");
}

#[test]
fn push_then_pull_round_trips_through_a_bare_remote() {
    let sandbox = Sandbox::new();
    let (bare, first) = sandbox.bare_and_clone();
    let first_runner = sandbox.runner(&first);
    smol::block_on(first_runner.push()).expect("the first push sets the upstream");
    let upstream = sandbox.git(&first, &["rev-parse", "--abbrev-ref", "@{upstream}"]);
    assert_eq!(
        upstream.trim(),
        "origin/main",
        "the first push sets upstream"
    );

    let second = sandbox.path("second");
    sandbox.git(
        sandbox.directory.path(),
        &[
            "clone",
            "-q",
            bare.to_str().expect("a UTF-8 path"),
            "second",
        ],
    );
    std::fs::write(first.join("b.txt"), "new").expect("b.txt is written");
    smol::block_on(first_runner.stage(&[PathBuf::from("b.txt")])).expect("b.txt is staged");
    smol::block_on(first_runner.commit("add b")).expect("the commit succeeds");
    smol::block_on(first_runner.push()).expect("a later push uses the upstream");

    let second_runner = sandbox.runner(&second);
    smol::block_on(second_runner.fetch()).expect("fetch succeeds");
    smol::block_on(second_runner.pull()).expect("a fast-forward pull succeeds");

    assert_eq!(
        std::fs::read_to_string(second.join("b.txt")).expect("b.txt arrived"),
        "new",
        "the pushed commit reaches the other clone"
    );
}

#[test]
fn pull_refuses_non_fast_forward_with_a_named_error() {
    let sandbox = Sandbox::new();
    let (bare, first) = sandbox.bare_and_clone();
    smol::block_on(sandbox.runner(&first).push()).expect("the first push succeeds");
    sandbox.git(
        sandbox.directory.path(),
        &[
            "clone",
            "-q",
            bare.to_str().expect("a UTF-8 path"),
            "second",
        ],
    );
    let second = sandbox.path("second");
    std::fs::write(second.join("remote.txt"), "r").expect("remote.txt is written");
    sandbox.git(&second, &["add", "remote.txt"]);
    sandbox.git(&second, &["commit", "-q", "-m", "remote"]);
    sandbox.git(&second, &["push", "-q"]);
    std::fs::write(first.join("local.txt"), "l").expect("local.txt is written");
    sandbox.git(&first, &["add", "local.txt"]);
    sandbox.git(&first, &["commit", "-q", "-m", "local"]);

    let result = smol::block_on(sandbox.runner(&first).pull());

    match result {
        Err(GitError::NeedsMerge { branch }) => assert_eq!(branch, "main"),
        other => panic!("a diverged pull must name the branch needing a merge: {other:?}"),
    }
}

#[test]
fn create_and_switch_branch() {
    let sandbox = Sandbox::new();
    let root = sandbox.repository("repo");
    let runner = sandbox.runner(&root);

    smol::block_on(runner.create_branch("feature")).expect("the branch is created");
    let after_create = smol::block_on(runner.branches()).expect("branches are listed");
    assert_eq!(
        after_create,
        vec![
            Branch {
                name: "feature".to_string(),
                is_head: true
            },
            Branch {
                name: "main".to_string(),
                is_head: false
            },
        ],
        "a created branch is checked out"
    );

    smol::block_on(runner.switch_branch("main")).expect("switching back succeeds");
    let after_switch = smol::block_on(runner.branches()).expect("branches are listed");
    assert!(
        after_switch
            .iter()
            .any(|branch| branch.name == "main" && branch.is_head),
        "main is checked out again: {after_switch:?}"
    );
    assert!(
        smol::block_on(runner.create_branch("--force")).is_err(),
        "a name that looks like an option is refused"
    );
}

#[test]
fn switch_with_dirty_conflicting_tree_reports_git_error() {
    let sandbox = Sandbox::new();
    let root = sandbox.repository("repo");
    let runner = sandbox.runner(&root);
    smol::block_on(runner.create_branch("feature")).expect("the branch is created");
    std::fs::write(root.join("a.txt"), "feature").expect("a.txt is modified");
    sandbox.git(&root, &["commit", "-q", "-am", "feature change"]);
    smol::block_on(runner.switch_branch("main")).expect("back on main");
    std::fs::write(root.join("a.txt"), "dirty").expect("a.txt is dirtied");

    let result = smol::block_on(runner.switch_branch("feature"));

    match result {
        Err(GitError::Run { reason }) => assert!(
            reason.starts_with("error:") && !reason.contains('\n'),
            "git's error line reaches the user: {reason}"
        ),
        other => panic!("a conflicting switch must fail: {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).expect("a.txt is readable"),
        "dirty",
        "the local change survives"
    );
}

#[test]
fn credential_prompt_never_blocks() {
    // A local server that demands credentials on every request.
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().expect("the bound address").port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 4096];
            if stream.read(&mut buffer).is_ok() {
                stream
                    .write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .ok();
            }
        }
    });
    let sandbox = Sandbox::new();
    let root = sandbox.repository("repo");
    sandbox.git(
        &root,
        &[
            "remote",
            "add",
            "origin",
            &format!("http://127.0.0.1:{port}/repo.git"),
        ],
    );
    let runner = sandbox.runner(&root);

    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        sender.send(smol::block_on(runner.fetch())).ok();
    });
    let result = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("fetch must fail rather than wait on a credential prompt");

    assert!(
        matches!(result, Err(GitError::Run { .. })),
        "a remote demanding credentials is an error: {result:?}"
    );
}
