//! Every changed file in a workspace, by request name where the file is an item
//! (REQ-COLLAB-02/04).
//!
//! The porcelain-v2 reading is Pustman's own: Zed's `crates/git/src/status.rs` (rev
//! 0cc1ffb6) parses the short `-z` format, whose entries carry no rename source, so only
//! its NUL-separated record walk carries over.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use workspace_store::ItemProblemKind;

use crate::status::{GitError, git_command};

/// What `git` answers when `root` is not inside a repository, on the `LC_ALL=C` message.
const NOT_A_REPOSITORY: &str = "not a git repository";

/// One side of a change — the index or the worktree — as porcelain v2's `XY` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    Unmodified,
    Modified,
    TypeChanged,
    Added,
    Deleted,
    Renamed,
    Copied,
    /// Both sides of a merge touched the file (`U`).
    Unmerged,
    /// Not tracked at all (`?`): neither side holds the file.
    Untracked,
}

impl FileState {
    fn from_code(code: char) -> Option<Self> {
        Some(match code {
            '.' => Self::Unmodified,
            'M' => Self::Modified,
            'T' => Self::TypeChanged,
            'A' => Self::Added,
            'D' => Self::Deleted,
            'R' => Self::Renamed,
            'C' => Self::Copied,
            'U' => Self::Unmerged,
            _ => return None,
        })
    }
}

/// What the changes panel calls one entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    /// Unmerged in git, or carrying conflict markers on disk (REQ-COLLAB-02).
    Conflicted,
    /// An item file that does not parse as its item (REQ-COLLAB-02: listed, never skipped).
    Invalid,
}

/// One changed file, relative to the workspace root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    /// Where a renamed or copied file came from.
    pub original_path: Option<PathBuf>,
    /// The staged side.
    pub index: FileState,
    /// The unstaged side.
    pub worktree: FileState,
    pub kind: ChangeKind,
    /// The item's name when the file is a readable workspace item; `None` for any other
    /// file (e.g. `protos/`), a deleted item, or one that does not parse.
    pub name: Option<String>,
}

impl Change {
    /// Whether any part of this change is staged.
    pub fn is_staged(&self) -> bool {
        !matches!(self.index, FileState::Unmodified | FileState::Untracked)
    }
}

/// Every changed file under the workspace `root`, with item names read from the files
/// (REQ-COLLAB-04). `Ok(None)` when `root` is not in a repository or `git` is absent,
/// the same as [`crate::status`].
///
/// # Errors
///
/// [`GitError::Run`] when `git` fails on a repository; [`GitError::Unreadable`] when its
/// output cannot be read.
pub async fn changes(root: &Path) -> Result<Option<Vec<Change>>, GitError> {
    let environment: Vec<_> = std::env::vars_os().collect();
    let Some(prefix) = run(root, environment.clone(), &["rev-parse", "--show-prefix"]).await?
    else {
        return Ok(None);
    };
    let prefix = prefix.trim_end_matches('\n').to_string();
    let Some(porcelain) = run(
        root,
        environment,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
            "--",
            ".",
        ],
    )
    .await?
    else {
        return Ok(None);
    };
    let mut changes = parse_porcelain(&porcelain, &prefix)?;

    // Parsing every item is file IO, so it runs off the caller's thread.
    let readings = smol::unblock({
        let root = root.to_path_buf();
        move || item_readings(&root)
    })
    .await;
    for change in &mut changes {
        match readings.get(&change.path) {
            Some(ItemReading::Name(name)) => change.name = Some(name.clone()),
            Some(ItemReading::Conflicted) => change.kind = ChangeKind::Conflicted,
            Some(ItemReading::Invalid) => change.kind = ChangeKind::Invalid,
            None => {}
        }
    }
    Ok(Some(changes))
}

/// Run one read-only git command in `root`; `Ok(None)` when there is no repository or no
/// `git`.
async fn run<I, K, V>(
    root: &Path,
    environment: I,
    arguments: &[&str],
) -> Result<Option<String>, GitError>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    let mut command = git_command(root, environment);
    command.args(arguments);
    let output = match command.output().await {
        Ok(output) => output,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(GitError::Run {
                reason: error.to_string(),
            });
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.contains(NOT_A_REPOSITORY) {
            return Ok(None);
        }
        let reason = if stderr.is_empty() {
            format!("git {} failed with {}", arguments.join(" "), output.status)
        } else {
            stderr
        };
        return Err(GitError::Run { reason });
    }
    String::from_utf8(output.stdout)
        .map(Some)
        .map_err(|error| unreadable(error.to_string()))
}

enum ItemReading {
    Name(String),
    Conflicted,
    Invalid,
}

/// What `workspace_store` makes of each item file under `root`. A folder that is not a
/// workspace has no items, so every change in it is listed by path alone.
fn item_readings(root: &Path) -> BTreeMap<PathBuf, ItemReading> {
    let Ok(snapshot) = workspace_store::open(root) else {
        return BTreeMap::new();
    };
    let mut readings = BTreeMap::new();
    for item in snapshot.items.values() {
        if let Some(path) = &item.path {
            readings.insert(path.clone(), ItemReading::Name(item.name()));
        }
    }
    for problem in snapshot.problems {
        let reading = match problem.kind {
            ItemProblemKind::ConflictMarkers => ItemReading::Conflicted,
            ItemProblemKind::InvalidJson { .. } => ItemReading::Invalid,
            // The other half of a rename/rename merge is a readable file, just not the
            // item kept; it stays listed by path.
            ItemProblemKind::DuplicateId { .. } => continue,
        };
        readings.insert(problem.path, reading);
    }
    readings
}

fn unreadable(reason: impl Into<String>) -> GitError {
    GitError::Unreadable {
        reason: reason.into(),
    }
}

/// A repository-relative path made relative to the workspace, which sits at `prefix` in
/// the repository (`git rev-parse --show-prefix`, trailing `/` included).
fn workspace_path(path: &str, prefix: &str) -> PathBuf {
    PathBuf::from(path.strip_prefix(prefix).unwrap_or(path))
}

/// Parse `git status --porcelain=v2 -z` records. Paths are never quoted under `-z`, so
/// spaces and any Unicode survive: the fixed fields are split off the front and the rest
/// of the record is the path.
fn parse_porcelain(porcelain: &str, prefix: &str) -> Result<Vec<Change>, GitError> {
    let mut records = porcelain.split('\0');
    let mut changes = Vec::new();
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        let Some((entry_type, rest)) = record.split_once(' ') else {
            return Err(unreadable(format!("unexpected status record {record:?}")));
        };
        let (field_count, renamed) = match entry_type {
            "#" | "!" => continue,
            "?" => {
                changes.push(Change {
                    path: workspace_path(rest, prefix),
                    original_path: None,
                    index: FileState::Untracked,
                    worktree: FileState::Untracked,
                    kind: ChangeKind::Untracked,
                    name: None,
                });
                continue;
            }
            // XY sub mH mI mW hH hI <path>
            "1" => (7, false),
            // XY sub mH mI mW hH hI Xscore <path> NUL <origPath>
            "2" => (8, true),
            // XY sub m1 m2 m3 mW h1 h2 h3 <path>
            "u" => (9, false),
            other => return Err(unreadable(format!("unknown status entry type {other:?}"))),
        };
        let mut fields = rest.splitn(field_count + 1, ' ');
        let xy = fields.next().unwrap_or_default();
        let path = fields
            .nth(field_count - 1)
            .ok_or_else(|| unreadable(format!("status record without a path: {record:?}")))?;
        let mut codes = xy.chars();
        let (Some(index), Some(worktree)) = (
            codes.next().and_then(FileState::from_code),
            codes.next().and_then(FileState::from_code),
        ) else {
            return Err(unreadable(format!("unknown status codes {xy:?}")));
        };
        let original_path = if renamed {
            let original = records
                .next()
                .ok_or_else(|| unreadable("rename record without its source path"))?;
            Some(workspace_path(original, prefix))
        } else {
            None
        };
        let kind = if entry_type == "u" {
            ChangeKind::Conflicted
        } else if renamed {
            ChangeKind::Renamed
        } else if index == FileState::Deleted || worktree == FileState::Deleted {
            ChangeKind::Deleted
        } else if index == FileState::Added {
            ChangeKind::Added
        } else {
            ChangeKind::Modified
        };
        changes.push(Change {
            path: workspace_path(path, prefix),
            original_path,
            index,
            worktree,
            kind,
            name: None,
        });
    }
    Ok(changes)
}

#[cfg(test)]
#[path = "changes_tests.rs"]
mod tests;
