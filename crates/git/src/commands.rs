//! Write-side git commands (REQ-COLLAB-04): stage/unstage, commit, fetch, pull, push and
//! branches. Argument shapes adapted from Zed's `crates/git/src/repository.rs` (rev
//! 0cc1ffb6b324165ec173a016c5548520c1eeb7ec, GPL-3.0-or-later, Copyright Zed Industries),
//! with its git2 paths dropped: everything here shells out to the user's `git`.
//!
//! Every command runs on `status`'s hardened `git_command` (`LC_ALL=C`,
//! `GIT_TERMINAL_PROMPT=0`) with a null stdin, so a remote that wants credentials the
//! user's helper cannot supply fails with an error instead of waiting on a prompt nobody
//! can see.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::status::{GitError, git_command};

/// The remote a first push sets as upstream.
const DEFAULT_REMOTE: &str = "origin";

/// One local branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    /// Whether this branch is checked out.
    pub is_head: bool,
}

/// Stage exactly `paths` — never `add -A`.
///
/// # Errors
///
/// [`GitError::Run`] with git's error line when `git add` fails.
pub async fn stage(root: &Path, paths: &[PathBuf]) -> Result<(), GitError> {
    Runner::from_process(root).stage(paths).await
}

/// Unstage exactly `paths`, keeping their working-tree contents.
///
/// # Errors
///
/// [`GitError::Run`] when git fails.
pub async fn unstage(root: &Path, paths: &[PathBuf]) -> Result<(), GitError> {
    Runner::from_process(root).unstage(paths).await
}

/// Commit the index with `message`.
///
/// # Errors
///
/// [`GitError::Run`] when `message` is blank or `git commit` fails.
pub async fn commit(root: &Path, message: &str) -> Result<(), GitError> {
    Runner::from_process(root).commit(message).await
}

/// Fetch every remote.
///
/// # Errors
///
/// [`GitError::Run`] when `git fetch` fails.
pub async fn fetch(root: &Path) -> Result<(), GitError> {
    Runner::from_process(root).fetch().await
}

/// Fast-forward the current branch to its upstream.
///
/// # Errors
///
/// [`GitError::NeedsMerge`] naming the branch when it has diverged; [`GitError::Run`]
/// for any other failure.
pub async fn pull(root: &Path) -> Result<(), GitError> {
    Runner::from_process(root).pull().await
}

/// Push the current branch, setting `origin/<branch>` as upstream on its first push.
///
/// # Errors
///
/// [`GitError::Run`] when `git push` fails.
pub async fn push(root: &Path) -> Result<(), GitError> {
    Runner::from_process(root).push().await
}

/// The local branches, sorted by name.
///
/// # Errors
///
/// [`GitError::Run`] when `git branch` fails; [`GitError::Unreadable`] on non-UTF-8 output.
pub async fn branches(root: &Path) -> Result<Vec<Branch>, GitError> {
    Runner::from_process(root).branches().await
}

/// Check out the existing branch `name`.
///
/// # Errors
///
/// [`GitError::Run`] when `name` is not a valid branch name or `git switch` fails (for
/// example because local changes would be overwritten).
pub async fn switch_branch(root: &Path, name: &str) -> Result<(), GitError> {
    Runner::from_process(root).switch_branch(name).await
}

/// Create the branch `name` at HEAD and check it out.
///
/// # Errors
///
/// [`GitError::Run`] when `name` is invalid or already exists.
pub async fn create_branch(root: &Path, name: &str) -> Result<(), GitError> {
    Runner::from_process(root).create_branch(name).await
}

/// The remote-tracking branches (`origin/feature/payments`), sorted by name, without
/// the remotes' symbolic `HEAD`s.
///
/// # Errors
///
/// [`GitError::Run`] when `git branch` fails; [`GitError::Unreadable`] on non-UTF-8 output.
pub async fn remote_branches(root: &Path) -> Result<Vec<String>, GitError> {
    Runner::from_process(root).remote_branches().await
}

/// Create a local branch tracking the remote branch `remote` (`origin/feature/payments`
/// gives `feature/payments`) and check it out.
///
/// # Errors
///
/// [`GitError::Run`] when `remote` is invalid, the local branch already exists or
/// `git switch` fails.
pub async fn track_branch(root: &Path, remote: &str) -> Result<(), GitError> {
    Runner::from_process(root).track_branch(remote).await
}

/// Create an empty repository in `root` (`git init`). Nothing is staged or committed
/// and no files besides `.git` are written.
///
/// # Errors
///
/// [`GitError::Run`] with git's error line when `git init` fails or git cannot start.
pub async fn init_repository(root: &Path) -> Result<(), GitError> {
    Runner::from_process(root).init().await
}

/// Runs git commands in one repository on a fixed base environment. Tests build it with
/// their own environment (an empty global config) rather than mutating the process
/// environment, which would race every other test.
pub(crate) struct Runner {
    root: PathBuf,
    environment: Vec<(OsString, OsString)>,
}

impl Runner {
    fn from_process(root: &Path) -> Self {
        Self::new(root, std::env::vars_os().collect())
    }

    pub(crate) fn new(root: &Path, environment: Vec<(OsString, OsString)>) -> Self {
        Self {
            root: root.to_path_buf(),
            environment,
        }
    }

    pub(crate) async fn init(&self) -> Result<(), GitError> {
        self.run(&["init", "--quiet"]).await.map(drop)
    }

    pub(crate) async fn stage(&self, paths: &[PathBuf]) -> Result<(), GitError> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut arguments: Vec<&OsStr> = vec!["add".as_ref(), "--".as_ref()];
        arguments.extend(paths.iter().map(|path| path.as_os_str()));
        self.run(&arguments).await.map(drop)
    }

    pub(crate) async fn unstage(&self, paths: &[PathBuf]) -> Result<(), GitError> {
        if paths.is_empty() {
            return Ok(());
        }
        // An unborn branch has no HEAD to reset to; dropping the paths from the index is
        // the same operation there.
        let has_head = self
            .run(&["rev-parse", "--verify", "--quiet", "HEAD"])
            .await
            .is_ok();
        let mut arguments: Vec<&OsStr> = if has_head {
            vec!["reset".as_ref(), "--quiet".as_ref()]
        } else {
            vec!["rm".as_ref(), "--cached".as_ref(), "--quiet".as_ref()]
        };
        arguments.push("--".as_ref());
        arguments.extend(paths.iter().map(|path| path.as_os_str()));
        self.run(&arguments).await.map(drop)
    }

    pub(crate) async fn commit(&self, message: &str) -> Result<(), GitError> {
        if message.trim().is_empty() {
            return Err(GitError::Run {
                reason: "commit message is empty".to_string(),
            });
        }
        self.run(&["commit", "--quiet", "--cleanup=strip", "-m", message])
            .await
            .map(drop)
    }

    pub(crate) async fn fetch(&self) -> Result<(), GitError> {
        self.run_remote(&["fetch", "--all", "--quiet"])
            .await
            .map(drop)
    }

    pub(crate) async fn pull(&self) -> Result<(), GitError> {
        match self.run_remote(&["pull", "--ff-only", "--quiet"]).await {
            Err(GitError::Run { reason }) if reason.contains("fast-forward") => {
                Err(GitError::NeedsMerge {
                    branch: self.current_branch().await?,
                })
            }
            other => other.map(drop),
        }
    }

    pub(crate) async fn push(&self) -> Result<(), GitError> {
        let has_upstream = self
            .run(&[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ])
            .await
            .is_ok();
        if has_upstream {
            self.run_remote(&["push", "--quiet"]).await.map(drop)
        } else {
            let branch = self.current_branch().await?;
            self.run_remote(&["push", "--quiet", "--set-upstream", DEFAULT_REMOTE, &branch])
                .await
                .map(drop)
        }
    }

    pub(crate) async fn branches(&self) -> Result<Vec<Branch>, GitError> {
        let output = self
            .run(&[
                "branch",
                "--list",
                "--sort=refname",
                "--format=%(HEAD)%00%(refname:short)",
            ])
            .await?;
        Ok(output
            .lines()
            .filter_map(|line| line.split_once('\0'))
            .map(|(head, name)| Branch {
                name: name.to_string(),
                is_head: head == "*",
            })
            .collect())
    }

    pub(crate) async fn switch_branch(&self, name: &str) -> Result<(), GitError> {
        check_branch_name(name)?;
        self.run(&["switch", "--quiet", name]).await.map(drop)
    }

    pub(crate) async fn create_branch(&self, name: &str) -> Result<(), GitError> {
        check_branch_name(name)?;
        self.run(&["switch", "--quiet", "--create", name])
            .await
            .map(drop)
    }

    pub(crate) async fn remote_branches(&self) -> Result<Vec<String>, GitError> {
        let output = self
            .run(&[
                "branch",
                "--remotes",
                "--list",
                "--sort=refname",
                "--format=%(symref)%00%(refname:short)",
            ])
            .await?;
        Ok(output
            .lines()
            .filter_map(|line| line.split_once('\0'))
            .filter(|(symref, _)| symref.is_empty())
            .map(|(_, name)| name.to_string())
            .collect())
    }

    pub(crate) async fn track_branch(&self, remote: &str) -> Result<(), GitError> {
        check_branch_name(remote)?;
        self.run(&["switch", "--quiet", "--track", remote])
            .await
            .map(drop)
    }

    async fn current_branch(&self) -> Result<String, GitError> {
        Ok(self
            .run(&["symbolic-ref", "--short", "HEAD"])
            .await?
            .trim()
            .to_string())
    }

    /// [`Self::run`] for a command that may reach a remote over SSH.
    ///
    /// ssh asks for passphrases and host-key confirmation on `/dev/tty`, not stdin, so a
    /// Pustman launched from a terminal would hang on a prompt nobody sees. Detaching git
    /// from the terminal (`setsid`) would need a new libc dependency, so instead ssh runs
    /// with `BatchMode=yes` — still honouring `~/.ssh/config`, agents and keys — unless
    /// the user already chose an ssh command (`GIT_SSH_COMMAND`, `GIT_SSH` or
    /// `core.sshCommand`), which is left exactly as configured.
    async fn run_remote<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Result<String, GitError> {
        let user_chose_ssh = self
            .environment
            .iter()
            .any(|(key, _)| key == "GIT_SSH_COMMAND" || key == "GIT_SSH")
            || self
                .run(&["config", "--get", "core.sshCommand"])
                .await
                .is_ok();
        let batch_mode = (!user_chose_ssh).then_some(("GIT_SSH_COMMAND", "ssh -o BatchMode=yes"));
        self.run_with(arguments, batch_mode).await
    }

    /// Run `git <arguments>` and return its stdout; a failure carries git's error line.
    async fn run<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Result<String, GitError> {
        self.run_with(arguments, None).await
    }

    async fn run_with<S: AsRef<OsStr>>(
        &self,
        arguments: &[S],
        extra_variable: Option<(&str, &str)>,
    ) -> Result<String, GitError> {
        let mut command = git_command(&self.root, self.environment.iter().cloned());
        if let Some((key, value)) = extra_variable {
            command.env(key, value);
        }
        command.args(arguments).stdin(Stdio::null());
        let output = command.output().await.map_err(|error| GitError::Run {
            reason: error.to_string(),
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(GitError::Run {
                reason: error_line(&stderr)
                    .unwrap_or_else(|| format!("git failed with {}", output.status)),
            });
        }
        String::from_utf8(output.stdout).map_err(|error| GitError::Unreadable {
            reason: error.to_string(),
        })
    }
}

/// The line of git's stderr worth a toast: the first `fatal:`/`error:` line, since git
/// prints hints and progress before it, else the first non-empty line.
fn error_line(stderr: &str) -> Option<String> {
    let mut lines = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let first = lines.clone().next()?;
    Some(
        lines
            .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
            .unwrap_or(first)
            .to_string(),
    )
}

/// Branch names go where git reads options, so one starting with `-` would be taken as
/// an option rather than a name.
fn check_branch_name(name: &str) -> Result<(), GitError> {
    if name.is_empty() || name.starts_with('-') {
        return Err(GitError::Run {
            reason: format!("{name:?} is not a valid branch name"),
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "commands_ssh_tests.rs"]
mod ssh_tests;
