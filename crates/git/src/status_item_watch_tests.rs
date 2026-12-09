//! A burst of watcher events re-asks git once, after the watcher goes quiet; and a
//! multi-line git error shows its first line in the strip.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::TestAppContext;
use ui::prelude::*;
use ui::test_support::init_test;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::WorkspaceSnapshot;

use super::{BranchItem, StatusAnswer, StatusSource, WATCHER_QUIET, first_line};
use crate::status::GitStatus;

/// A source that counts how often git was asked.
#[derive(Default)]
struct CountingSource(AtomicUsize);

impl StatusSource for CountingSource {
    fn status(&self, _root: PathBuf) -> StatusAnswer {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(Some(GitStatus {
            branch: "main".to_owned(),
            dirty: 0,
        }))))
    }
}

#[gpui::test]
fn a_burst_of_watcher_events_starts_one_git_status(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(workspace::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let open = cx
        .update(|_window, cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has its workspace state");
    let source = Arc::new(CountingSource::default());
    let item = cx.update(|window, cx| {
        let source: Arc<dyn StatusSource> = source.clone();
        cx.new(|cx| BranchItem::new(source, window, cx))
    });
    item.update(cx, |item, cx| item.watch_open(&open, cx));
    cx.run_until_parked();
    let before = source.0.load(Ordering::SeqCst);

    let snapshot = || WorkspaceSnapshot {
        root: PathBuf::from("/work/commerce-api"),
        items: BTreeMap::new(),
        problems: Vec::new(),
        read_only: false,
    };
    for _ in 0..5 {
        open.update(cx, |open, cx| open.set_snapshot(snapshot(), cx));
    }
    cx.run_until_parked();
    assert_eq!(
        source.0.load(Ordering::SeqCst),
        before,
        "git is not asked while the watcher is still busy"
    );

    cx.executor().advance_clock(WATCHER_QUIET);
    cx.run_until_parked();
    assert_eq!(
        source.0.load(Ordering::SeqCst),
        before + 1,
        "the burst re-asks git once"
    );
    assert_eq!(
        item.read_with(cx, |item, _cx| item.readout()).as_deref(),
        Some("main  0")
    );
}

#[test]
fn a_multi_line_git_error_shows_its_first_non_blank_line() {
    let message = "\n  fatal: detected dubious ownership in repository at '/work'\nTo add an exception for this directory, call:\n";
    assert_eq!(
        first_line(message),
        "fatal: detected dubious ownership in repository at '/work'"
    );
}
