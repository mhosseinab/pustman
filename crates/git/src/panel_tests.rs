//! The Git panel. git answers come from an in-memory backend rather than a real
//! `git` child: a `smol::process` future is woken by the async-io reactor's thread, which
//! GPUI's test scheduler refuses (the Decision `status_item`'s tests share). The
//! backend records every command, so what the panel asks git to do is asserted exactly.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use ui::components::toast::toast_message_selector;
use ui::prelude::*;
use ui::test_support::{draw_window, init_test, press_key};
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::WorkspaceSnapshot;

use super::{
    Answer, EMPTY_STATE_ID, GitBackend, GitPanel, LIST_SELECTOR, Listing, RepositoryState,
};
use crate::changes::{Change, ChangeKind, FileState};
use crate::commands::Branch;
use crate::status::GitError;

/// What the fake repository answers, and what the panel asked of it.
#[derive(Default)]
struct FakeRepository {
    state: Option<RepositoryState>,
    push_error: Option<String>,
    commits: Vec<(Vec<PathBuf>, Vec<PathBuf>, String)>,
    reads: usize,
}

#[derive(Clone, Default)]
struct FakeBackend(Arc<Mutex<FakeRepository>>);

impl FakeBackend {
    fn with(state: Option<RepositoryState>) -> Self {
        let backend = Self::default();
        backend.repository().state = state;
        backend
    }

    fn repository(&self) -> std::sync::MutexGuard<'_, FakeRepository> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

impl GitBackend for FakeBackend {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        let mut repository = self.repository();
        repository.reads += 1;
        let state = repository.state.clone();
        Box::pin(std::future::ready(Ok(state)))
    }

    fn commit(
        &self,
        _root: PathBuf,
        stage: Vec<PathBuf>,
        unstage: Vec<PathBuf>,
        message: String,
    ) -> Answer<()> {
        self.repository().commits.push((stage, unstage, message));
        Box::pin(std::future::ready(Ok(())))
    }

    fn fetch(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn pull(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn push(&self, _root: PathBuf) -> Answer<()> {
        let answer = match self.repository().push_error.clone() {
            Some(reason) => Err(GitError::Run { reason }),
            None => Ok(()),
        };
        Box::pin(std::future::ready(answer))
    }

    fn branches(&self, _root: PathBuf) -> Answer<Vec<Branch>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn switch_branch(&self, _root: PathBuf, _name: String) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
}

fn change(path: &str, kind: ChangeKind, name: Option<&str>) -> Change {
    let worktree = match kind {
        ChangeKind::Deleted => FileState::Deleted,
        ChangeKind::Untracked => FileState::Untracked,
        _ => FileState::Modified,
    };
    Change {
        path: PathBuf::from(path),
        original_path: None,
        index: if kind == ChangeKind::Untracked {
            FileState::Untracked
        } else {
            FileState::Unmodified
        },
        worktree,
        kind,
        name: name.map(str::to_owned),
    }
}

/// The board's fixture: branch main, one modified, one new and one deleted file.
fn board_state() -> RepositoryState {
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
                ChangeKind::Untracked,
                Some("Create order"),
            ),
            change("environments/legacy.json", ChangeKind::Deleted, None),
        ],
    }
}

/// A workspace window with the panel registered in its left dock, open on it.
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
                dock.show_panel(super::PANEL_ID, window, cx);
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
fn panel_lists_changes_by_request_name(cx: &mut TestAppContext) {
    let (panel, cx) = panel_window(cx, FakeBackend::with(Some(board_state())));
    let labels: Vec<String> = panel.read_with(cx, |panel, _cx| {
        panel.rows().iter().map(|row| row.label()).collect()
    });
    assert_eq!(
        labels,
        ["List orders", "Create order", "legacy.json"],
        "items are listed by request name; other files by file name"
    );
    for path in [
        "collections/orders/list-orders.json",
        "collections/orders/create-order.json",
        "environments/legacy.json",
    ] {
        assert!(
            cx.debug_bounds(format!("git-row-{path}").leak()).is_some(),
            "the row for {path} is drawn"
        );
    }
    assert!(
        panel.read_with(cx, |panel, _cx| panel.rows().iter().all(|row| row.checked)),
        "every row starts checked"
    );
}

#[gpui::test]
fn commit_stages_only_checked_rows_and_clears_message(cx: &mut TestAppContext) {
    let backend = FakeBackend::with(Some(board_state()));
    let (panel, cx) = panel_window(cx, backend.clone());
    panel.update(cx, |panel, cx| panel.set_checked(1, false, cx));
    let message = panel.read_with(cx, |panel, _cx| panel.message().clone());
    message.update(cx, |message, cx| {
        message.set_text("Add create-order request", cx)
    });
    draw_window(cx);
    let focus = panel.read_with(cx, |panel, cx| panel.focus_handle(cx));
    cx.update(|window, cx| {
        window.focus(&focus, cx);
        focus.dispatch_action(&pustman_actions::git::Commit, window, cx);
    });
    cx.run_until_parked();

    let commits = backend.repository().commits.clone();
    assert_eq!(
        commits,
        vec![(
            vec![
                PathBuf::from("collections/orders/list-orders.json"),
                PathBuf::from("environments/legacy.json"),
            ],
            Vec::new(),
            "Add create-order request".to_owned(),
        )],
        "only the checked rows are staged, and the message is committed"
    );
    assert_eq!(
        message.read_with(cx, |message, _cx| message.text()),
        "",
        "the message clears after a successful commit"
    );
}

#[gpui::test]
fn push_failure_shows_toast_with_git_message(cx: &mut TestAppContext) {
    let backend = FakeBackend::with(Some(board_state()));
    backend.repository().push_error = Some("failed to push some refs to 'origin'".to_owned());
    let (panel, cx) = panel_window(cx, backend);
    let focus = panel.read_with(cx, |panel, cx| panel.focus_handle(cx));
    cx.update(|window, cx| {
        window.focus(&focus, cx);
        focus.dispatch_action(&pustman_actions::git::Push, window, cx);
    });
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(
            toast_message_selector("Push failed: failed to push some refs to 'origin'").leak()
        )
        .is_some(),
        "the failed push is toasted with git's own error line"
    );
}

#[gpui::test]
fn not_a_repository_shows_empty_state(cx: &mut TestAppContext) {
    let (panel, cx) = panel_window(cx, FakeBackend::with(None));
    assert_eq!(
        panel.read_with(cx, |panel, _cx| panel.listing().clone()),
        Listing::NotARepository
    );
    assert!(
        cx.debug_bounds(format!("{EMPTY_STATE_ID}-title").leak())
            .is_some(),
        "the not-a-repository empty state is drawn"
    );
    assert!(
        cx.debug_bounds(LIST_SELECTOR).is_none(),
        "no change list is drawn outside a repository"
    );
}

#[gpui::test]
fn list_is_keyboard_navigable_and_space_toggles_check(cx: &mut TestAppContext) {
    let (panel, cx) = panel_window(cx, FakeBackend::with(Some(board_state())));
    let focus = panel.read_with(cx, |panel, _cx| panel.list_focus_handle().clone());
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
    press_key(cx, "down");
    press_key(cx, "down");
    press_key(cx, "space");
    cx.run_until_parked();
    let checked: Vec<bool> = panel.read_with(cx, |panel, _cx| {
        panel.rows().iter().map(|row| row.checked).collect()
    });
    assert_eq!(
        checked,
        [true, false, true],
        "Down moves to the second row and Space unchecks it"
    );
}

#[gpui::test]
fn panel_refreshes_after_external_file_change(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(workspace::init);
    let backend = FakeBackend::with(Some(RepositoryState {
        branch: "main".to_owned(),
        changes: Vec::new(),
    }));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let panel = cx
        .cx
        .update(|cx| super::register(&workspace, Arc::new(backend.clone()), cx))
        .expect("the panel registers once");
    let open = cx
        .update(|_window, cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has its workspace state");
    let root = PathBuf::from("/work/commerce-api");
    let snapshot = || WorkspaceSnapshot {
        root: root.clone(),
        items: BTreeMap::new(),
        problems: Vec::new(),
        read_only: false,
    };
    open.update(cx, |open, cx| open.set_snapshot(snapshot(), cx));
    cx.run_until_parked();
    assert!(panel.read_with(cx, |panel, _cx| panel.rows().is_empty()));

    // A file changes on disk; the watcher lands a fresh snapshot.
    backend.repository().state = Some(board_state());
    open.update(cx, |open, cx| open.set_snapshot(snapshot(), cx));
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |panel, _cx| panel.rows().len()),
        3,
        "the watcher's snapshot re-reads the repository"
    );
}
