//! The not-a-repository state's "Initialize Git repository" button (board 88:1489):
//! a click runs `git init` through the real CLI backend, a failure is toasted with git's
//! error line, and the button is disabled while git runs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::components::toast::toast_message_selector;
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use crate::commands::Branch;
use crate::panel::{
    Answer, GitBackend, GitCli, GitPanel, INIT_BUTTON_ID, Listing, PANEL_ID, RepositoryState,
};
use crate::status::GitError;

/// Never a repository; `init` answers with `init_error`, or waits on `hold_init`.
#[derive(Default)]
struct FakeFolder {
    inits: usize,
    init_error: Option<String>,
    hold_init: Option<smol::channel::Receiver<()>>,
}

#[derive(Clone, Default)]
struct FakeBackend(Arc<Mutex<FakeFolder>>);

impl FakeBackend {
    fn folder(&self) -> MutexGuard<'_, FakeFolder> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

fn done() -> Answer<()> {
    Box::pin(std::future::ready(Ok(())))
}

impl GitBackend for FakeBackend {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn commit(&self, _: PathBuf, _: Vec<PathBuf>, _: Vec<PathBuf>, _: String) -> Answer<()> {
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

    fn init(&self, _root: PathBuf) -> Answer<()> {
        let mut folder = self.folder();
        folder.inits += 1;
        if let Some(reason) = folder.init_error.clone() {
            return Box::pin(std::future::ready(Err(GitError::Run { reason })));
        }
        match folder.hold_init.clone() {
            Some(release) => Box::pin(async move {
                release.recv().await.ok();
                Ok(())
            }),
            None => done(),
        }
    }
}

fn panel_window<'a>(
    cx: &'a mut TestAppContext,
    backend: Arc<dyn GitBackend>,
    root: &Path,
) -> (Entity<GitPanel>, &'a mut VisualTestContext) {
    cx.update(init_test);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| {
        let panel = cx.new(|cx| GitPanel::new(backend, workspace.downgrade(), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
            workspace.left_dock().clone().update(cx, |dock, cx| {
                dock.show_panel(PANEL_ID, window, cx);
            });
        });
        panel
    });
    let root = root.to_path_buf();
    panel.update(cx, |panel, cx| panel.set_root(Some(root), cx));
    cx.run_until_parked();
    draw_window(cx);
    (panel, cx)
}

fn click_init(cx: &mut VisualTestContext) {
    let Some(bounds) = cx.debug_bounds(INIT_BUTTON_ID) else {
        panic!("the Initialize Git repository button is drawn");
    };
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
}

#[gpui::test]
fn clicking_initialize_runs_git_init_and_leaves_the_not_a_repository_state(
    cx: &mut TestAppContext,
) {
    let folder = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
    let (panel, cx) = panel_window(cx, Arc::new(GitCli), folder.path());
    assert_eq!(
        panel.read_with(cx, |panel, _cx| panel.listing().clone()),
        Listing::NotARepository
    );

    click_init(cx);
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        folder.path().join(".git").is_dir(),
        "git init ran in the folder"
    );
    assert_eq!(
        panel.read_with(cx, |panel, _cx| panel.listing().clone()),
        Listing::Ready,
        "the panel refreshed into the empty-changes state"
    );
    assert!(panel.read_with(cx, |panel, _cx| panel.rows().is_empty()));
    assert!(cx.debug_bounds(INIT_BUTTON_ID).is_none());
    let entries: Vec<String> = std::fs::read_dir(folder.path())
        .unwrap_or_else(|error| panic!("read_dir: {error}"))
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        entries,
        vec![".git".to_owned()],
        "no .gitignore or other file"
    );
}

#[gpui::test]
fn a_failed_git_init_shows_an_error_toast_with_gits_message(cx: &mut TestAppContext) {
    let backend = FakeBackend::default();
    backend.folder().init_error = Some("fatal: cannot mkdir .git: Permission denied".to_owned());
    let (panel, cx) = panel_window(cx, Arc::new(backend), Path::new("/work/readonly"));

    click_init(cx);
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        cx.debug_bounds(
            toast_message_selector("git init failed: fatal: cannot mkdir .git: Permission denied")
                .leak()
        )
        .is_some(),
        "the failure is toasted with git's own error line"
    );
    assert_eq!(
        panel.read_with(cx, |panel, _cx| panel.listing().clone()),
        Listing::NotARepository
    );
}

#[gpui::test]
fn the_initialize_button_is_disabled_while_git_runs(cx: &mut TestAppContext) {
    let backend = FakeBackend::default();
    let (release, hold) = smol::channel::bounded(1);
    backend.folder().hold_init = Some(hold);
    let (panel, cx) = panel_window(cx, Arc::new(backend.clone()), Path::new("/work/new"));

    click_init(cx);
    cx.run_until_parked();
    draw_window(cx);
    assert!(panel.read_with(cx, |panel, _cx| panel.is_running_command()));

    click_init(cx);
    cx.run_until_parked();
    assert_eq!(
        backend.folder().inits,
        1,
        "a click on the disabled button starts nothing"
    );

    release.try_send(()).ok();
    cx.run_until_parked();
    assert!(!panel.read_with(cx, |panel, _cx| panel.is_running_command()));
}
