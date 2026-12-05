//! The Git panel's branch switcher (board 100:5158). git answers come from an
//! in-memory backend, as in `panel_tests.rs`: a `smol::process` future is woken by the
//! async-io reactor's thread, which GPUI's test scheduler refuses.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{
    BranchEntry, BranchPicker, CREATE_SELECTOR, ERROR_SELECTOR, PICKER_SELECTOR, filter_entries,
};
use crate::commands::Branch;
use crate::panel::{Answer, GitBackend, GitPanel, PANEL_ID, RepositoryState};
use crate::status::{GitError, GitStatus};
use crate::status_item::{BranchItem, StatusAnswer, StatusSource};

const DIRTY_TREE: &str =
    "error: Your local changes would be overwritten by checkout. Commit or discard them first.";

/// One fake repository both the panel and the status bar read.
#[derive(Default)]
struct Repository {
    head: String,
    local: Vec<String>,
    remote: Vec<String>,
    /// What a switch answers with: `Some(reason)` fails it.
    switch_fails: Option<String>,
    switched: Vec<String>,
    created: Vec<String>,
    tracked: Vec<String>,
}

#[derive(Clone, Default)]
struct FakeGit(Arc<Mutex<Repository>>);

impl FakeGit {
    fn commerce_api() -> Self {
        let git = Self::default();
        {
            let mut repository = git.repository();
            repository.head = "main".to_owned();
            repository.local = vec![
                "feature/orders".to_owned(),
                "main".to_owned(),
                "release/1.4".to_owned(),
            ];
            repository.remote = vec!["origin/feature/payments".to_owned()];
        }
        git
    }

    fn repository(&self) -> MutexGuard<'_, Repository> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn checkout(&self, name: String) -> Answer<()> {
        let mut repository = self.repository();
        if let Some(reason) = repository.switch_fails.clone() {
            return Box::pin(std::future::ready(Err(GitError::Run { reason })));
        }
        repository.head = name.clone();
        repository.switched.push(name);
        Box::pin(std::future::ready(Ok(())))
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
        Box::pin(std::future::ready(Ok(())))
    }

    fn fetch(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn pull(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn push(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn branches(&self, _root: PathBuf) -> Answer<Vec<Branch>> {
        let repository = self.repository();
        let branches = repository
            .local
            .iter()
            .map(|name| Branch {
                name: name.clone(),
                is_head: *name == repository.head,
            })
            .collect();
        Box::pin(std::future::ready(Ok(branches)))
    }

    fn remote_branches(&self, _root: PathBuf) -> Answer<Vec<String>> {
        Box::pin(std::future::ready(Ok(self.repository().remote.clone())))
    }

    fn switch_branch(&self, _root: PathBuf, name: String) -> Answer<()> {
        self.checkout(name)
    }

    fn create_branch(&self, _root: PathBuf, name: String) -> Answer<()> {
        self.repository().created.push(name.clone());
        self.checkout(name)
    }

    fn track_branch(&self, _root: PathBuf, remote: String) -> Answer<()> {
        let short = remote
            .split_once('/')
            .map_or(remote.clone(), |(_, short)| short.to_owned());
        if self.repository().local.contains(&short) {
            return Box::pin(std::future::ready(Err(GitError::Run {
                reason: format!("fatal: a branch named '{short}' already exists"),
            })));
        }
        self.repository().tracked.push(remote);
        self.checkout(short)
    }
}

impl StatusSource for FakeGit {
    fn status(&self, _root: PathBuf) -> StatusAnswer {
        let branch = self.repository().head.clone();
        Box::pin(std::future::ready(Ok(Some(GitStatus { branch, dirty: 0 }))))
    }
}

struct Harness<'a> {
    panel: Entity<GitPanel>,
    status: Entity<BranchItem>,
    cx: &'a mut VisualTestContext,
}

fn open_switcher(cx: &mut TestAppContext, git: FakeGit) -> Harness<'_> {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let root = PathBuf::from("/work/commerce-api");
    let (panel, status) = cx.update(|window, cx| {
        let panel =
            cx.new(|cx| GitPanel::new(Arc::new(git.clone()), workspace.downgrade(), window, cx));
        let status = cx.new(|cx| BranchItem::new(Arc::new(git.clone()), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
            workspace.left_dock().clone().update(cx, |dock, cx| {
                dock.show_panel(PANEL_ID, window, cx);
            });
            workspace.status_bar().update(cx, |status_bar, cx| {
                status_bar.add_left_item(status.clone(), cx);
            });
        });
        (panel, status)
    });
    panel.update(cx, |panel, cx| panel.set_root(Some(root.clone()), cx));
    status.update(cx, |status, cx| status.set_root(Some(root), cx));
    cx.run_until_parked();
    cx.update(|window, cx| panel.update(cx, |panel, cx| panel.open_branch_menu(window, cx)));
    cx.run_until_parked();
    draw_window(cx);
    Harness { panel, status, cx }
}

impl Harness<'_> {
    fn picker(&mut self) -> Entity<BranchPicker> {
        match self
            .panel
            .read_with(self.cx, |panel, _cx| panel.branch_picker())
        {
            Some(picker) => picker,
            None => panic!("the branch menu is open"),
        }
    }

    fn entries(&mut self) -> Vec<BranchEntry> {
        let picker = self.picker();
        picker.read_with(self.cx, |picker, _cx| picker.entries().to_vec())
    }
}

#[gpui::test]
fn picker_lists_local_and_remote_branches(cx: &mut TestAppContext) {
    let mut harness = open_switcher(cx, FakeGit::commerce_api());
    assert_eq!(
        harness.entries(),
        vec![
            BranchEntry::Local {
                name: "main".to_owned(),
                is_head: true
            },
            BranchEntry::Local {
                name: "feature/orders".to_owned(),
                is_head: false
            },
            BranchEntry::Local {
                name: "release/1.4".to_owned(),
                is_head: false
            },
            BranchEntry::Remote {
                name: "origin/feature/payments".to_owned()
            },
        ],
        "local branches, checked-out first, then remote ones"
    );
    assert!(
        harness.cx.debug_bounds(PICKER_SELECTOR).is_some(),
        "the switcher draws under the branch button"
    );

    harness.cx.simulate_input("pay");
    assert_eq!(
        harness.entries(),
        vec![
            BranchEntry::Create {
                name: "pay".to_owned()
            },
            BranchEntry::Remote {
                name: "origin/feature/payments".to_owned()
            },
        ],
        "typing filters local and remote branches alike"
    );
}

#[gpui::test]
fn enter_switches_and_status_bar_updates(cx: &mut TestAppContext) {
    let git = FakeGit::commerce_api();
    let harness = open_switcher(cx, git.clone());
    assert_eq!(
        harness
            .status
            .read_with(harness.cx, |status, _cx| status.readout()),
        Some("main  0".to_owned())
    );

    harness.cx.simulate_keystrokes("down enter");
    harness.cx.run_until_parked();

    assert_eq!(git.repository().switched, vec!["feature/orders".to_owned()]);
    assert!(
        !harness
            .panel
            .read_with(harness.cx, |panel, _cx| panel.has_branch_menu()),
        "a switch that lands closes the menu"
    );
    assert_eq!(
        harness
            .panel
            .read_with(harness.cx, |panel, _cx| panel.branch().map(str::to_owned)),
        Some("feature/orders".to_owned())
    );
    assert_eq!(
        harness
            .status
            .read_with(harness.cx, |status, _cx| status.readout()),
        Some("feature/orders  0".to_owned()),
        "the status-bar branch label follows the switch"
    );
}

#[gpui::test]
fn typed_new_name_offers_create_branch(cx: &mut TestAppContext) {
    let git = FakeGit::commerce_api();
    let mut harness = open_switcher(cx, git.clone());
    harness.cx.simulate_input("feature/refunds");
    assert_eq!(
        harness.entries(),
        vec![BranchEntry::Create {
            name: "feature/refunds".to_owned()
        }],
        "a name no branch has offers only Create branch"
    );
    draw_window(harness.cx);
    assert!(harness.cx.debug_bounds(CREATE_SELECTOR).is_some());

    harness.cx.simulate_keystrokes("enter");
    harness.cx.run_until_parked();
    assert_eq!(git.repository().created, vec!["feature/refunds".to_owned()]);
    assert_eq!(
        harness
            .status
            .read_with(harness.cx, |status, _cx| status.readout()),
        Some("feature/refunds  0".to_owned())
    );
}

#[gpui::test]
fn blocked_switch_shows_inline_error(cx: &mut TestAppContext) {
    let git = FakeGit::commerce_api();
    git.repository().switch_fails = Some(DIRTY_TREE.to_owned());
    let mut harness = open_switcher(cx, git.clone());

    harness.cx.simulate_keystrokes("down enter");
    harness.cx.run_until_parked();

    let picker = harness.picker();
    assert_eq!(
        picker.read_with(harness.cx, |picker, _cx| picker
            .error()
            .map(|error| error.to_string())),
        Some(DIRTY_TREE.to_owned()),
        "git's own message is shown in the menu"
    );
    draw_window(harness.cx);
    assert!(
        harness.cx.debug_bounds(ERROR_SELECTOR).is_some(),
        "the message is drawn under the list"
    );
    assert_eq!(
        harness
            .status
            .read_with(harness.cx, |status, _cx| status.readout()),
        Some("main  0".to_owned()),
        "nothing switched"
    );
}

#[gpui::test]
fn remote_row_of_an_existing_local_branch_switches_to_it(cx: &mut TestAppContext) {
    let git = FakeGit::commerce_api();
    git.repository()
        .remote
        .push("origin/release/1.4".to_owned());
    let harness = open_switcher(cx, git.clone());
    harness.cx.simulate_input("origin/release/1.4");
    harness.cx.simulate_keystrokes("enter");
    harness.cx.run_until_parked();

    assert!(
        git.repository().tracked.is_empty(),
        "no `git switch --track`"
    );
    assert_eq!(git.repository().switched, vec!["release/1.4".to_owned()]);
}

#[gpui::test]
fn query_naming_a_remote_branch_tracks_it_without_offering_create(cx: &mut TestAppContext) {
    let git = FakeGit::commerce_api();
    git.repository()
        .local
        .push("feature/payments-old".to_owned());
    let mut harness = open_switcher(cx, git.clone());
    harness.cx.simulate_input("feature/payments");
    assert!(
        !harness
            .entries()
            .iter()
            .any(|entry| matches!(entry, BranchEntry::Create { .. })),
        "the remote branch's short name counts as a branch"
    );
    harness.cx.simulate_keystrokes("enter");
    harness.cx.run_until_parked();

    assert_eq!(
        git.repository().tracked,
        vec!["origin/feature/payments".to_owned()]
    );
    assert!(git.repository().created.is_empty());
}

#[test]
fn names_git_cannot_take_get_no_create_row() {
    for query in ["-bad", "two words", "a..b"] {
        assert!(
            !filter_entries(&[], &[], query)
                .iter()
                .any(|entry| matches!(entry, BranchEntry::Create { .. })),
            "{query:?} is offered as a new branch"
        );
    }
}
