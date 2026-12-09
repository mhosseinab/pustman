//! The toast a failed branch switch shows names what did not happen.

use super::{Command, failure_message};
use crate::status::GitError;

#[test]
fn a_failed_branch_switch_says_the_branches_could_not_be_switched() {
    let error = GitError::Run {
        reason: "fatal: invalid reference: feature/orders".to_owned(),
    };
    assert_eq!(
        failure_message(Command::SwitchBranch, &error),
        "Couldn't switch branches: fatal: invalid reference: feature/orders"
    );
}

#[test]
fn other_commands_keep_their_failed_wording() {
    let error = GitError::Run {
        reason: "failed to push some refs to 'origin'".to_owned(),
    };
    assert_eq!(
        failure_message(Command::Push, &error),
        "Push failed: failed to push some refs to 'origin'"
    );
}
