//! The branch switcher's dismissal and one-switch-at-a-time contract (board 100:5158):
//! Escape and a click outside close it, a second Enter while a switch runs starts no
//! second switch, and a choice made while another git command holds the repository is
//! refused inline with "Another git command is running". git answers come from an
//! in-memory backend: a `smol::process` future is woken by the async-io reactor's
//! thread, which GPUI's test scheduler refuses.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{BranchPicker, ERROR_SELECTOR, PICKER_SELECTOR};
use crate::commands::Branch;
use crate::panel::{Answer, GitBackend, GitPanel, PANEL_ID, RepositoryState};

const ANOTHER_COMMAND: &str = "Another git command is running";

/// A clean repository on `main` with one other branch. A held command waits until the
/// test releases it.
#[derive(Default)]
struct Repository {
    head: String,
    switches: Vec<String>,
    fetches: usize,
    hold_switch: Option<smol::channel::Receiver<()>>,
    hold_fetch: Option<smol::channel::Receiver<()>>,
}

#[derive(Clone, Default)]
struct FakeGit(Arc<Mutex<Repository>>);

impl FakeGit {
    fn on_main() -> Self {
        let git = Self::default();
        git.repository().head = "main".to_owned();
        git
    }

    fn repository(&self) -> MutexGuard<'_, Repository> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

fn done() -> Answer<()> {
    Box::pin(std::future::ready(Ok(())))
}

/// Finish once `release` sends, or at once when nothing holds the command.
fn held(release: Option<smol::channel::Receiver<()>>) -> Answer<()> {
    match release {
        Some(release) => Box::pin(async move {
            release.recv().await.ok();
            Ok(())
        }),
        None => done(),
    }
}

impl GitBackend for FakeGit {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        let branch = self.repository().head.clone();
        Box::pin(std::future::ready(Ok(Some(RepositoryState {
            branch,
            changes: Vec::new(),
        }))))
    }

    fn commit(&self, _: PathBuf, _: Vec<PathBuf>, _: Vec<PathBuf>, _: String) -> Answer<()> {
        done()
    }

    fn fetch(&self, _root: PathBuf) -> Answer<()> {
        let mut repository = self.repository();
        repository.fetches += 1;
        held(repository.hold_fetch.clone())
    }

    fn pull(&self, _root: PathBuf) -> Answer<()> {
        done()
    }

    fn push(&self, _root: PathBuf) -> Answer<()> {
        done()
    }

    fn branches(&self, _root: PathBuf) -> Answer<Vec<Branch>> {
        let head = self.repository().head.clone();
        let branches = ["feature/orders", "main"]
            .into_iter()
            .map(|name| Branch {
                name: name.to_owned(),
                is_head: name == head,
            })
            .collect();
        Box::pin(std::future::ready(Ok(branches)))
    }

    fn switch_branch(&self, _root: PathBuf, name: String) -> Answer<()> {
        let mut repository = self.repository();
        repository.switches.push(name.clone());
        repository.head = name;
        held(repository.hold_switch.clone())
    }
}

/// The panel with its branch switcher open and its filter focused.
fn open_switcher(
    cx: &mut TestAppContext,
    git: FakeGit,
) -> (Entity<GitPanel>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| {
        let panel = cx.new(|cx| GitPanel::new(Arc::new(git), workspace.downgrade(), window, cx));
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
    assert!(
        cx.debug_bounds(PICKER_SELECTOR).is_some(),
        "the switcher is open"
    );
    (panel, cx)
}

fn picker(panel: &Entity<GitPanel>, cx: &mut VisualTestContext) -> Entity<BranchPicker> {
    match panel.read_with(cx, |panel, _cx| panel.branch_picker()) {
        Some(picker) => picker,
        None => panic!("the branch menu is open"),
    }
}

fn assert_closed(panel: &Entity<GitPanel>, cx: &mut VisualTestContext) {
    assert!(
        !panel.read_with(cx, |panel, _cx| panel.has_branch_menu()),
        "the menu closed"
    );
    draw_window(cx);
    assert!(
        cx.debug_bounds(PICKER_SELECTOR).is_none(),
        "the switcher is no longer drawn"
    );
}

#[gpui::test]
fn escape_closes_the_branch_switcher_without_switching(cx: &mut TestAppContext) {
    let git = FakeGit::on_main();
    let (panel, cx) = open_switcher(cx, git.clone());

    cx.simulate_keystrokes("down escape");
    cx.run_until_parked();

    assert_closed(&panel, cx);
    assert!(git.repository().switches.is_empty(), "nothing switched");
}

#[gpui::test]
fn a_click_outside_closes_the_branch_switcher_without_switching(cx: &mut TestAppContext) {
    let git = FakeGit::on_main();
    let (panel, cx) = open_switcher(cx, git.clone());
    let Some(menu) = cx.debug_bounds(PICKER_SELECTOR) else {
        panic!("the switcher is drawn");
    };
    let Some(bar) = cx.debug_bounds("status-bar") else {
        panic!("the status bar is drawn");
    };
    let outside = bar.center();
    assert!(
        !menu.contains(&outside),
        "the click lands outside the switcher"
    );

    cx.simulate_click(outside, Modifiers::none());
    cx.run_until_parked();

    assert_closed(&panel, cx);
    assert!(git.repository().switches.is_empty(), "nothing switched");
}

#[gpui::test]
fn a_second_enter_while_the_switch_runs_starts_no_second_switch(cx: &mut TestAppContext) {
    let git = FakeGit::on_main();
    let (release, hold) = smol::channel::bounded(1);
    git.repository().hold_switch = Some(hold);
    let (panel, cx) = open_switcher(cx, git.clone());

    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert!(panel.read_with(cx, |panel, _cx| panel.is_running_command()));
    let picker = picker(&panel, cx);
    assert!(
        picker.read_with(cx, |picker, _cx| picker.busy),
        "the switcher waits for its switch"
    );

    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        git.repository().switches,
        vec!["feature/orders".to_owned()],
        "the second Enter started nothing"
    );
    assert_eq!(
        picker.read_with(cx, |picker, _cx| picker.error().cloned()),
        None,
        "a press the switcher swallowed is not reported as a refusal"
    );

    release.try_send(()).ok();
    cx.run_until_parked();
    assert_eq!(git.repository().switches, vec!["feature/orders".to_owned()]);
    assert_closed(&panel, cx);
}

#[gpui::test]
fn choosing_a_branch_while_another_git_command_runs_says_so_in_the_switcher(
    cx: &mut TestAppContext,
) {
    let git = FakeGit::on_main();
    let (release, hold) = smol::channel::bounded(1);
    git.repository().hold_fetch = Some(hold);
    let (panel, cx) = open_switcher(cx, git.clone());
    let focus = panel.read_with(cx, |panel, cx| panel.focus_handle(cx));
    cx.update(|window, cx| focus.dispatch_action(&pustman_actions::git::Fetch, window, cx));
    cx.run_until_parked();
    assert_eq!(git.repository().fetches, 1);
    assert!(panel.read_with(cx, |panel, _cx| panel.has_branch_menu()));

    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();

    let picker = picker(&panel, cx);
    assert_eq!(
        picker.read_with(cx, |picker, _cx| picker.error().map(ToString::to_string)),
        Some(ANOTHER_COMMAND.to_owned())
    );
    draw_window(cx);
    assert!(
        cx.debug_bounds(ERROR_SELECTOR).is_some(),
        "the refusal is drawn under the list"
    );
    assert!(git.repository().switches.is_empty(), "nothing switched");
    assert!(
        panel.read_with(cx, |panel, _cx| panel.has_branch_menu()),
        "the menu stays open to try again"
    );

    release.try_send(()).ok();
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        git.repository().switches,
        vec!["feature/orders".to_owned()],
        "once the fetch lands the switcher takes the choice again"
    );
}
