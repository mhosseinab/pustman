//! Escape on the item diff tab: focus lands back on the panel row only after the deferred
//! tab close has run, so the pane cannot take it back on close.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Focusable, TestAppContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::ItemDiffView;
use crate::changes::{Change, ChangeKind, FileState};
use crate::commands::Branch;
use crate::item_diff::{DiffContent, ItemDiff};
use crate::panel::{Answer, GitBackend, GitPanel, RepositoryState};

struct OneChange(ItemDiff);

impl GitBackend for OneChange {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        let change = Change {
            path: self.0.path.clone(),
            original_path: None,
            index: FileState::Unmodified,
            worktree: FileState::Modified,
            kind: ChangeKind::Modified,
            name: Some("List orders".to_owned()),
        };
        Box::pin(std::future::ready(Ok(Some(RepositoryState {
            branch: "main".to_owned(),
            changes: vec![change],
        }))))
    }
    fn commit(&self, _: PathBuf, _: Vec<PathBuf>, _: Vec<PathBuf>, _: String) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn fetch(&self, _: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn pull(&self, _: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn push(&self, _: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn branches(&self, _: PathBuf) -> Answer<Vec<Branch>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn switch_branch(&self, _: PathBuf, _: String) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn item_diff(&self, _: PathBuf, _: PathBuf) -> Answer<Option<ItemDiff>> {
        Box::pin(std::future::ready(Ok(Some(self.0.clone()))))
    }
}

#[gpui::test]
fn test_escape_leaves_the_panel_row_focused_after_the_deferred_close(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let diff = ItemDiff {
        path: PathBuf::from("collections/orders/list-orders.json"),
        has_old: true,
        has_new: true,
        content: DiffContent::Fields(Vec::new()),
    };
    let panel = cx.update(|window, cx| {
        let panel = cx
            .new(|cx| GitPanel::new(Arc::new(OneChange(diff)), workspace.downgrade(), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
            workspace.left_dock().clone().update(cx, |dock, cx| {
                dock.show_panel(crate::panel::PANEL_ID, window, cx);
            });
        });
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.set_root(Some(PathBuf::from("/work/commerce-api")), cx)
    });
    cx.run_until_parked();
    draw_window(cx);
    let list = panel.read_with(cx, |panel, _cx| panel.list_focus_handle().clone());
    cx.update(|window, cx| window.focus(&list, cx));
    draw_window(cx);
    press_key(cx, "enter");
    cx.run_until_parked();
    draw_window(cx);
    let open_view = |cx: &mut gpui::VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .items()
                .find_map(|item| item.to_any_view().downcast::<ItemDiffView>().ok())
        })
    };
    let view = open_view(cx).expect("Enter opens the diff");
    let view_focus = view.read_with(cx, |view, cx| view.focus_handle(cx));
    assert!(cx.update(|window, _cx| view_focus.is_focused(window)));

    press_key(cx, "escape");
    cx.run_until_parked();

    assert!(open_view(cx).is_none(), "the deferred close has run");
    assert!(
        cx.update(|window, _cx| list.is_focused(window)),
        "the panel row holds focus once the deferred close has flushed, not the pane"
    );
}
