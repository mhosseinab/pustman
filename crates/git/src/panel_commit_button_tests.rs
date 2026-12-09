//! The Commit button driven through the rendered panel (board 88:1127): a click on the
//! enabled button commits exactly the checked files, and a click on the button disabled
//! with no file checked starts no commit. git answers come from an in-memory backend, as
//! in `panel_tests.rs`: a `smol::process` future is woken by the async-io reactor's
//! thread, which GPUI's test scheduler refuses.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use crate::changes::{Change, ChangeKind, FileState};
use crate::commands::Branch;
use crate::panel::{Answer, COMMIT_BUTTON_ID, GitBackend, GitPanel, PANEL_ID, RepositoryState};

/// One commit the panel asked for: the paths it staged and its message.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Committed {
    stage: Vec<PathBuf>,
    message: String,
}

#[derive(Default)]
struct FakeRepository {
    commits: Vec<Committed>,
}

#[derive(Clone, Default)]
struct FakeBackend(Arc<Mutex<FakeRepository>>);

impl FakeBackend {
    fn repository(&self) -> MutexGuard<'_, FakeRepository> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

fn done() -> Answer<()> {
    Box::pin(std::future::ready(Ok(())))
}

fn change(path: &str) -> Change {
    Change {
        path: PathBuf::from(path),
        original_path: None,
        index: FileState::Unmodified,
        worktree: FileState::Modified,
        kind: ChangeKind::Modified,
        name: None,
    }
}

impl GitBackend for FakeBackend {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        Box::pin(std::future::ready(Ok(Some(RepositoryState {
            branch: "main".to_owned(),
            changes: vec![
                change("collections/orders/list-orders.json"),
                change("collections/orders/create-order.json"),
                change("environments/legacy.json"),
            ],
        }))))
    }

    fn commit(
        &self,
        _root: PathBuf,
        stage: Vec<PathBuf>,
        _unstage: Vec<PathBuf>,
        message: String,
    ) -> Answer<()> {
        self.repository().commits.push(Committed { stage, message });
        done()
    }

    fn fetch(&self, _root: PathBuf) -> Answer<()> {
        done()
    }

    fn pull(&self, _root: PathBuf) -> Answer<()> {
        done()
    }

    fn push(&self, _root: PathBuf) -> Answer<()> {
        done()
    }

    fn branches(&self, _root: PathBuf) -> Answer<Vec<Branch>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn switch_branch(&self, _root: PathBuf, _name: String) -> Answer<()> {
        done()
    }
}

/// The panel over the three-change repository, a commit message typed.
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
    let message = panel.read_with(cx, |panel, _cx| panel.message().clone());
    message.update(cx, |message, cx| {
        message.set_text("Add create-order request", cx)
    });
    draw_window(cx);
    (panel, cx)
}

fn click_commit(cx: &mut VisualTestContext) {
    let Some(bounds) = cx.debug_bounds(COMMIT_BUTTON_ID) else {
        panic!("the Commit button is drawn");
    };
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn clicking_commit_commits_exactly_the_checked_files(cx: &mut TestAppContext) {
    let backend = FakeBackend::default();
    let (panel, cx) = panel_window(cx, backend.clone());
    panel.update(cx, |panel, cx| panel.set_checked(2, false, cx));
    draw_window(cx);

    click_commit(cx);

    assert_eq!(
        backend.repository().commits,
        vec![Committed {
            stage: vec![
                PathBuf::from("collections/orders/list-orders.json"),
                PathBuf::from("collections/orders/create-order.json"),
            ],
            message: "Add create-order request".to_owned(),
        }],
        "one commit of the two checked files, with the typed message"
    );
}

#[gpui::test]
fn clicking_the_commit_button_with_no_file_checked_starts_no_commit(cx: &mut TestAppContext) {
    let backend = FakeBackend::default();
    let (panel, cx) = panel_window(cx, backend.clone());
    panel.update(cx, |panel, cx| {
        for index in 0..3 {
            panel.set_checked(index, false, cx);
        }
    });
    draw_window(cx);

    click_commit(cx);

    assert!(
        backend.repository().commits.is_empty(),
        "a click on the disabled Commit button starts nothing"
    );
    assert!(!panel.read_with(cx, |panel, _cx| panel.is_running_command()));
}
