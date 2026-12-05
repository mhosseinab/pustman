//! Thin wrapper over the user's own `git` CLI (PRD REQ-COLLAB-03/04).
//!
//! Pustman shells out to `git`: there is no embedded Git library [D], so the credential
//! setup, configuration and hooks the user already has all apply. Every command runs
//! through `smol::process` and is awaited off the foreground thread — nothing here blocks
//! the UI (AGENTS.md › Async & concurrency).
//!
//! [`status`] is the first of the wrapper's commands: the branch and dirty count the
//! status bar shows when the workspace sits inside a repository (REQ-COLLAB-03).

mod changes;
mod commands;
mod item_diff;
mod status;

pub use commands::{
    Branch, branches, commit, create_branch, fetch, init_repository, pull, push, remote_branches,
    stage, switch_branch, track_branch, unstage,
};

pub use changes::{Change, ChangeKind, FileState, changes};
pub use item_diff::{
    DiffBase, DiffContent, DiffLine, FieldChange, FieldValues, ItemDiff, LineTag, item_diff,
};
pub use status::{GitError, GitStatus, status};

#[cfg(feature = "gpui")]
mod panel;
#[cfg(feature = "gpui")]
mod status_item;

#[cfg(feature = "gpui")]
pub use status_item::init;

#[cfg(all(test, feature = "gpui"))]
#[path = "git_panel_states_tests.rs"]
mod git_panel_states_tests;

#[cfg(all(test, feature = "gpui"))]
#[path = "git_panel_toggle_tests.rs"]
mod git_panel_toggle_tests;

#[cfg(feature = "gpui")]
mod diff_view;

#[cfg(all(test, feature = "gpui"))]
#[path = "git_panel_init_tests.rs"]
mod git_panel_init_tests;

#[cfg(feature = "gpui")]
mod branch_picker;
