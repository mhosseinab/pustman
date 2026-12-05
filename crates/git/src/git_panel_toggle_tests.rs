//! Space on a focused row checkbox flips that row once: the list's own Space handler
//! must not toggle a second row (or the same one back) on top of the checkbox's.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::TestAppContext;
use ui::prelude::*;
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use crate::changes::{Change, ChangeKind, FileState};
use crate::commands::Branch;
use crate::panel::{Answer, GitBackend, GitPanel, PANEL_ID, RepositoryState};

struct ThreeChanges;

impl GitBackend for ThreeChanges {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        let change = |path: &str, name: &str| Change {
            path: PathBuf::from(path),
            original_path: None,
            index: FileState::Unmodified,
            worktree: FileState::Modified,
            kind: ChangeKind::Modified,
            name: Some(name.to_owned()),
        };
        Box::pin(std::future::ready(Ok(Some(RepositoryState {
            branch: "main".to_owned(),
            changes: vec![
                change("collections/orders/list-orders.json", "List orders"),
                change("collections/orders/create-order.json", "Create order"),
                change("collections/orders/get-order.json", "Get order"),
            ],
        }))))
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
        Box::pin(std::future::ready(Ok(())))
    }

    fn pull(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn push(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn branches(&self, _root: PathBuf) -> Answer<Vec<Branch>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn switch_branch(&self, _root: PathBuf, _name: String) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
}

#[gpui::test]
fn space_on_a_focused_row_checkbox_flips_only_that_row_once(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| {
        let panel =
            cx.new(|cx| GitPanel::new(Arc::new(ThreeChanges), workspace.downgrade(), window, cx));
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

    let list = panel.read_with(cx, |panel, _cx| panel.list_focus_handle().clone());
    cx.update(|window, cx| window.focus(&list, cx));
    draw_window(cx);
    // From the list, Tab walks into the rows' checkboxes: the third one.
    for _ in 0..3 {
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        draw_window(cx);
    }
    let (list_focused, inside_list) =
        cx.update(|window, cx| (list.is_focused(window), list.contains_focused(window, cx)));
    assert!(
        !list_focused && inside_list,
        "a row checkbox inside the list holds focus"
    );
    press_key(cx, "space");
    cx.run_until_parked();
    let checked: Vec<bool> = panel.read_with(cx, |panel, _cx| {
        panel.rows().iter().map(|row| row.checked).collect()
    });
    assert_eq!(
        checked,
        [true, true, false],
        "the third row's checkbox flips once and no other row moves"
    );
}
