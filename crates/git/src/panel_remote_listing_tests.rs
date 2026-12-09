//! The branch switcher opens on the local branches when git cannot list the remote
//! ones. git answers come from an in-memory backend (see `panel_tests.rs` for why).

use std::path::PathBuf;
use std::sync::Arc;

use gpui::TestAppContext;
use ui::components::toast::toast_message_selector;
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{Answer, GitBackend, GitPanel, PANEL_ID, RepositoryState};
use crate::branch_picker::BranchEntry;
use crate::commands::Branch;
use crate::status::GitError;

const REMOTE_FAILURE: &str = "fatal: bad config line 1 in file .git/config";

/// A repository on `main` with two local branches whose remote listing always fails.
struct NoRemotes;

fn ready<T: Send + 'static>(value: Result<T, GitError>) -> Answer<T> {
    Box::pin(std::future::ready(value))
}

impl GitBackend for NoRemotes {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        ready(Ok(Some(RepositoryState {
            branch: "main".to_owned(),
            changes: Vec::new(),
        })))
    }

    fn commit(&self, _: PathBuf, _: Vec<PathBuf>, _: Vec<PathBuf>, _: String) -> Answer<()> {
        ready(Ok(()))
    }

    fn fetch(&self, _root: PathBuf) -> Answer<()> {
        ready(Ok(()))
    }

    fn pull(&self, _root: PathBuf) -> Answer<()> {
        ready(Ok(()))
    }

    fn push(&self, _root: PathBuf) -> Answer<()> {
        ready(Ok(()))
    }

    fn branches(&self, _root: PathBuf) -> Answer<Vec<Branch>> {
        ready(Ok(vec![
            Branch {
                name: "feature/orders".to_owned(),
                is_head: false,
            },
            Branch {
                name: "main".to_owned(),
                is_head: true,
            },
        ]))
    }

    fn remote_branches(&self, _root: PathBuf) -> Answer<Vec<String>> {
        ready(Err(GitError::Run {
            reason: REMOTE_FAILURE.to_owned(),
        }))
    }

    fn switch_branch(&self, _root: PathBuf, _name: String) -> Answer<()> {
        ready(Ok(()))
    }
}

#[gpui::test]
fn a_failing_remote_listing_still_opens_the_switcher_on_local_branches(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| {
        let panel =
            cx.new(|cx| GitPanel::new(Arc::new(NoRemotes), workspace.downgrade(), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
            workspace.left_dock().clone().update(cx, |dock, cx| {
                dock.show_panel(PANEL_ID, window, cx);
            });
        });
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.set_root(Some(PathBuf::from("/work/commerce-api")), cx)
    });
    cx.run_until_parked();

    cx.update(|window, cx| panel.update(cx, |panel, cx| panel.open_branch_menu(window, cx)));
    cx.run_until_parked();
    draw_window(cx);

    let picker = panel.read_with(cx, |panel, _cx| panel.branch_picker());
    let Some(picker) = picker else {
        panic!("the switcher opens although the remote branches could not be listed");
    };
    let entries = picker.read_with(cx, |picker, _cx| picker.entries().to_vec());
    assert!(
        entries.contains(&BranchEntry::Local {
            name: "feature/orders".to_owned(),
            is_head: false,
        }),
        "the local branches are offered: {entries:?}"
    );
    let message = format!("Remote branches could not be listed: {REMOTE_FAILURE}");
    assert!(
        cx.debug_bounds(toast_message_selector(&message).leak())
            .is_some(),
        "the remote listing failure still reaches the user"
    );
}
