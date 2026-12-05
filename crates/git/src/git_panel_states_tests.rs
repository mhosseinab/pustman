//! The Git panel's spec-board states (board 88:1127): the Commit label, the clean state,
//! the error state, dispatch with no change list drawn, and the branch menu's own task.
//! git answers come from an in-memory backend, as in `panel_tests.rs`: a `smol::process`
//! future is woken by the async-io reactor's thread, which GPUI's test scheduler refuses.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use crate::changes::{Change, ChangeKind, FileState};
use crate::commands::Branch;
use crate::panel::{
    Ahead, Answer, BRANCH_SWITCHER_ID, CLEAN_STATE_ID, COMMIT_BUTTON_ID, ERROR_REASON_ID,
    FETCH_BUTTON_ID, GitBackend, GitPanel, Listing, PANEL_ID, PULL_BUTTON_ID, PUSH_BUTTON_ID,
    RepositoryState, TRY_AGAIN_ID, clean_message, commit_label,
};
use crate::status::GitError;

/// What the fake repository answers. `read` is the next status answer; a held
/// command never finishes until the test releases it.
#[derive(Default)]
struct FakeRepository {
    read: Option<Result<Option<RepositoryState>, String>>,
    ahead: Option<Ahead>,
    fetches: usize,
    pulls: usize,
    hold_fetch: Option<smol::channel::Receiver<()>>,
    branches: Option<smol::channel::Receiver<Vec<Branch>>>,
}

#[derive(Clone, Default)]
struct FakeBackend(Arc<Mutex<FakeRepository>>);

impl FakeBackend {
    fn reading(state: RepositoryState) -> Self {
        let backend = Self::default();
        backend.repository().read = Some(Ok(Some(state)));
        backend
    }

    fn repository(&self) -> MutexGuard<'_, FakeRepository> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

impl GitBackend for FakeBackend {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        let answer = match self.repository().read.clone() {
            Some(Ok(state)) => Ok(state),
            Some(Err(reason)) => Err(GitError::Run { reason }),
            None => Ok(None),
        };
        Box::pin(std::future::ready(answer))
    }

    fn commit(
        &self,
        _root: PathBuf,
        _stage: Vec<PathBuf>,
        _unstage: Vec<PathBuf>,
        _message: String,
    ) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn fetch(&self, _root: PathBuf) -> Answer<()> {
        let mut repository = self.repository();
        repository.fetches += 1;
        match repository.hold_fetch.clone() {
            Some(release) => Box::pin(async move {
                release.recv().await.ok();
                Ok(())
            }),
            None => Box::pin(std::future::ready(Ok(()))),
        }
    }

    fn pull(&self, _root: PathBuf) -> Answer<()> {
        self.repository().pulls += 1;
        Box::pin(std::future::ready(Ok(())))
    }

    fn push(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn branches(&self, _root: PathBuf) -> Answer<Vec<Branch>> {
        match self.repository().branches.clone() {
            Some(answer) => Box::pin(async move {
                answer.recv().await.map_err(|error| GitError::Run {
                    reason: error.to_string(),
                })
            }),
            None => Box::pin(std::future::ready(Ok(Vec::new()))),
        }
    }

    fn switch_branch(&self, _root: PathBuf, _name: String) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn ahead(&self, _root: PathBuf) -> Answer<Option<Ahead>> {
        Box::pin(std::future::ready(Ok(self.repository().ahead.clone())))
    }
}

fn change(path: &str, kind: ChangeKind, name: Option<&str>) -> Change {
    Change {
        path: PathBuf::from(path),
        original_path: None,
        index: FileState::Unmodified,
        worktree: FileState::Modified,
        kind,
        name: name.map(str::to_owned),
    }
}

fn three_changes() -> RepositoryState {
    RepositoryState {
        branch: "main".to_owned(),
        changes: vec![
            change(
                "collections/orders/list-orders.json",
                ChangeKind::Modified,
                Some("List orders"),
            ),
            change(
                "collections/orders/create-order.json",
                ChangeKind::Modified,
                Some("Create order"),
            ),
            change("environments/legacy.json", ChangeKind::Modified, None),
        ],
    }
}

fn clean() -> RepositoryState {
    RepositoryState {
        branch: "main".to_owned(),
        changes: Vec::new(),
    }
}

fn panel_window(
    cx: &mut TestAppContext,
    backend: FakeBackend,
) -> (Entity<GitPanel>, &mut VisualTestContext) {
    cx.update(init_test);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| {
        let panel =
            cx.new(|cx| GitPanel::new(Arc::new(backend), workspace.downgrade(), window, cx));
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
    draw_window(cx);
    (panel, cx)
}

#[gpui::test]
fn commit_button_counts_checked_files_and_is_disabled_at_zero(cx: &mut TestAppContext) {
    assert_eq!(commit_label(2), "Commit 2 files");
    assert_eq!(commit_label(1), "Commit 1 file");
    let (panel, cx) = panel_window(cx, FakeBackend::reading(three_changes()));
    let message = panel.read_with(cx, |panel, _cx| panel.message().clone());
    message.update(cx, |message, cx| {
        message.set_text("Add create-order request", cx)
    });
    panel.update(cx, |panel, cx| panel.set_checked(1, false, cx));
    draw_window(cx);
    assert!(cx.debug_bounds(COMMIT_BUTTON_ID).is_some());
    assert!(panel.read_with(cx, |panel, cx| panel.can_commit_now(cx)));
    panel.update(cx, |panel, cx| {
        panel.set_checked(0, false, cx);
        panel.set_checked(2, false, cx);
    });
    draw_window(cx);
    assert!(
        !panel.read_with(cx, |panel, cx| panel.can_commit_now(cx)),
        "with no file checked there is nothing to commit"
    );
}

#[gpui::test]
fn clean_state_hides_commit_area_and_offers_push_only_when_ahead(cx: &mut TestAppContext) {
    let backend = FakeBackend::reading(clean());
    backend.repository().ahead = Some(Ahead {
        upstream: "origin/main".to_owned(),
        commits: 2,
    });
    let (panel, cx) = panel_window(cx, backend.clone());
    assert_eq!(
        clean_message(Some(&Ahead {
            upstream: "origin/main".to_owned(),
            commits: 2,
        })),
        "Working tree clean. 2 commits ahead of origin/main."
    );
    assert!(cx.debug_bounds(CLEAN_STATE_ID).is_some());
    assert!(
        cx.debug_bounds(COMMIT_BUTTON_ID).is_none(),
        "the commit area is hidden"
    );
    assert!(
        cx.debug_bounds(PUSH_BUTTON_ID).is_some(),
        "Push is reachable"
    );

    backend.repository().ahead = None;
    panel.update(cx, |panel, cx| panel.refresh(cx));
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(clean_message(None), "Working tree clean.");
    assert!(
        cx.debug_bounds(PUSH_BUTTON_ID).is_none(),
        "nothing to push: no Push"
    );
}

#[gpui::test]
fn error_state_keeps_branch_row_and_shows_gits_first_line(cx: &mut TestAppContext) {
    let backend = FakeBackend::reading(clean());
    let (panel, cx) = panel_window(cx, backend.clone());
    backend.repository().read = Some(Err(
        "fatal: not a git repository (or any parent): .git\nhint: more".to_owned(),
    ));
    panel.update(cx, |panel, cx| panel.refresh(cx));
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        panel.read_with(cx, |panel, _cx| panel.listing().clone()),
        Listing::Failed("fatal: not a git repository (or any parent): .git".into()),
        "git's first line, not the wrapper's framing"
    );
    assert!(
        cx.debug_bounds(BRANCH_SWITCHER_ID).is_some(),
        "branch row kept"
    );
    assert!(cx.debug_bounds(ERROR_REASON_ID).is_some());
    assert!(cx.debug_bounds(TRY_AGAIN_ID).is_some());
    assert!(cx.debug_bounds(COMMIT_BUTTON_ID).is_none());
}

#[gpui::test]
fn header_commands_dispatch_with_no_list_drawn_and_wait_for_the_running_one(
    cx: &mut TestAppContext,
) {
    let backend = FakeBackend::reading(clean());
    let (release, hold) = smol::channel::bounded(1);
    backend.repository().hold_fetch = Some(hold);
    let (panel, cx) = panel_window(cx, backend.clone());
    assert!(
        cx.debug_bounds(FETCH_BUTTON_ID).is_some(),
        "Fetch is in the header"
    );
    assert!(
        cx.debug_bounds(PULL_BUTTON_ID).is_some(),
        "Pull is in the header"
    );

    let focus = panel.read_with(cx, |panel, cx| panel.focus_handle(cx));
    cx.update(|window, cx| {
        window.focus(&focus, cx);
        focus.dispatch_action(&pustman_actions::git::Fetch, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.repository().fetches,
        1,
        "Fetch ran with no change list"
    );
    assert!(panel.read_with(cx, |panel, _cx| panel.is_running_command()));

    cx.update(|window, cx| focus.dispatch_action(&pustman_actions::git::Pull, window, cx));
    cx.run_until_parked();
    assert_eq!(
        backend.repository().pulls,
        0,
        "Pull waits for the running Fetch"
    );

    release.try_send(()).ok();
    cx.run_until_parked();
    assert!(!panel.read_with(cx, |panel, _cx| panel.is_running_command()));
    cx.update(|window, cx| focus.dispatch_action(&pustman_actions::git::Pull, window, cx));
    cx.run_until_parked();
    assert_eq!(backend.repository().pulls, 1);
}

#[gpui::test]
fn refresh_does_not_cancel_the_branch_menu_read(cx: &mut TestAppContext) {
    let backend = FakeBackend::reading(clean());
    let (answer, branches) = smol::channel::bounded(1);
    backend.repository().branches = Some(branches);
    let (panel, cx) = panel_window(cx, backend);
    cx.update(|window, cx| panel.update(cx, |panel, cx| panel.open_branch_menu(window, cx)));
    panel.update(cx, |panel, cx| panel.refresh(cx));
    cx.run_until_parked();
    answer
        .try_send(vec![
            Branch {
                name: "feature/orders".to_owned(),
                is_head: false,
            },
            Branch {
                name: "main".to_owned(),
                is_head: true,
            },
        ])
        .ok();
    cx.run_until_parked();
    assert!(
        panel.read_with(cx, |panel, _cx| panel.has_branch_menu()),
        "the branch menu opens though a refresh ran meanwhile"
    );
}
