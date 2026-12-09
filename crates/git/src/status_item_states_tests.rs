//! The status bar branch item's two non-readout states (REQ-COLLAB-03): a repository git
//! cannot read shows git's first line as an inline error, never hidden, and a folder
//! outside any repository hides the item. The answer comes from a settable source
//! rather than a real `git` child: a `smol::process` future is woken by the async-io
//! reactor's thread, which GPUI's test scheduler refuses.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{BRANCH_SELECTOR, BranchItem, StatusAnswer, StatusSource};
use crate::status::{GitError, GitStatus};

/// What the next `git status` answers; `Err` holds git's message.
type Reply = Result<Option<GitStatus>, String>;

#[derive(Clone)]
struct SettableSource(Arc<Mutex<Reply>>);

impl SettableSource {
    fn new(reply: Reply) -> Self {
        Self(Arc::new(Mutex::new(reply)))
    }

    fn reply(&self) -> MutexGuard<'_, Reply> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

impl StatusSource for SettableSource {
    fn status(&self, _root: PathBuf) -> StatusAnswer {
        let answer = self
            .reply()
            .clone()
            .map_err(|reason| GitError::Run { reason });
        Box::pin(std::future::ready(answer))
    }
}

fn on_main() -> Reply {
    Ok(Some(GitStatus {
        branch: "main".to_owned(),
        dirty: 2,
    }))
}

/// The item in a workspace's status bar, pointed at a folder and drawn.
fn status_item(
    cx: &mut TestAppContext,
    source: SettableSource,
) -> (Entity<BranchItem>, &mut VisualTestContext) {
    cx.update(init_test);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let item = cx.update(|window, cx| cx.new(|cx| BranchItem::new(Arc::new(source), window, cx)));
    workspace.update(cx, |workspace, cx| {
        workspace.status_bar().update(cx, |status_bar, cx| {
            status_bar.add_left_item(item.clone(), cx);
        });
    });
    item.update(cx, |item, cx| {
        item.set_root(Some(PathBuf::from("/work/pustman")), cx)
    });
    cx.run_until_parked();
    draw_window(cx);
    (item, cx)
}

/// Re-ask git, as a watcher event or a refocus would, and redraw.
fn refresh(item: &Entity<BranchItem>, cx: &mut VisualTestContext) {
    item.update(cx, |item, cx| item.refresh(cx));
    cx.run_until_parked();
    draw_window(cx);
}

fn drawn_width(cx: &mut VisualTestContext) -> f32 {
    match cx.debug_bounds(BRANCH_SELECTOR) {
        Some(bounds) => f32::from(bounds.size.width),
        None => 0.,
    }
}

#[gpui::test]
fn a_repository_git_cannot_read_shows_gits_first_line_in_place_of_the_readout(
    cx: &mut TestAppContext,
) {
    let source = SettableSource::new(on_main());
    let (item, cx) = status_item(cx, source.clone());
    assert_eq!(
        item.read_with(cx, |item, _cx| item.readout()).as_deref(),
        Some("main  2")
    );

    *source.reply() = Err(
        "fatal: detected dubious ownership in repository at '/work/pustman'\nTo add an exception, call:"
            .to_owned(),
    );
    refresh(&item, cx);

    assert_eq!(
        item.read_with(cx, |item, _cx| item.readout()),
        None,
        "the stale branch is not shown as if it were current"
    );
    let problem = item.read_with(cx, |item, _cx| item.problem.clone());
    let Some(problem) = problem else {
        panic!("the failure is kept for the strip, not dropped as \"no repository\"");
    };
    assert_eq!(
        super::first_line(&problem),
        "git could not be run: fatal: detected dubious ownership in repository at '/work/pustman'",
        "the strip shows one line: git's first"
    );
    assert!(
        drawn_width(cx) > 0.,
        "the error is drawn in the status bar, not hidden"
    );
}

#[gpui::test]
fn a_folder_outside_any_repository_hides_the_branch_item(cx: &mut TestAppContext) {
    let source = SettableSource::new(on_main());
    let (item, cx) = status_item(cx, source.clone());
    let readout_width = drawn_width(cx);
    assert!(readout_width > 0., "inside a repository the readout shows");

    *source.reply() = Ok(None);
    refresh(&item, cx);

    assert_eq!(item.read_with(cx, |item, _cx| item.readout()), None);
    assert!(item.read_with(cx, |item, _cx| item.problem.is_none()));
    assert_eq!(
        drawn_width(cx),
        0.,
        "outside a repository the item draws nothing"
    );
}
