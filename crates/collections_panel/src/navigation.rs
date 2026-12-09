//! The Collections tree's keyboard navigation and the tabs its Enter opens: the
//! selection model — which row the arrows are on and how it moves through the tree — and
//! the five handlers behind Up, Down, Left, Right and Enter.
//!
//! The keys are bound here, in code, against [`COLLECTIONS_TREE_CONTEXT`] (the
//! `variable_autocomplete` shape): `assets/keymaps/` is the home of the PRD's command
//! actions (`pustman_actions`), while these are one component's navigation gestures —
//! the same split `ui::init` draws for its `TabBar` and menus.

use api_model::ItemId;
use gpui::{Focusable, ScrollStrategy, UniformListScrollHandle};
use request_editor::open_item::{open_item, show_open_error};
use ui::prelude::*;
use workspace_store::ItemBody;

use crate::tree::{CollectionsTree, TreeRow};

/// The key context the tree answers the keyboard in; [`init`] binds the arrows and Enter
/// against it.
pub const COLLECTIONS_TREE_CONTEXT: &str = "CollectionsTree";

// Left and Right are this tree's own: a component action pair no other list answers.
gpui::actions!(
    collections,
    [
        /// Collapses the selected container — or moves the selection to its parent row.
        Collapse,
        /// Expands the selected container — or moves the selection to its first child row.
        Expand,
    ]
);

/// Bind the tree's five keys once per app, in [`COLLECTIONS_TREE_CONTEXT`].
pub fn init(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("up", SelectPrevious, Some(COLLECTIONS_TREE_CONTEXT)),
        gpui::KeyBinding::new("down", SelectNext, Some(COLLECTIONS_TREE_CONTEXT)),
        gpui::KeyBinding::new("left", Collapse, Some(COLLECTIONS_TREE_CONTEXT)),
        gpui::KeyBinding::new("right", Expand, Some(COLLECTIONS_TREE_CONTEXT)),
        gpui::KeyBinding::new("enter", Activate, Some(COLLECTIONS_TREE_CONTEXT)),
    ]);
}

/// The tree's keyboard state: which row the selection is on, the scroll handle that keeps
/// that row in view as the arrows move it, and the request tabs Enter has
/// opened — keyed by the request's [`ItemId`], so one request owns one tab (REQ-UI-02).
pub(crate) struct Navigation {
    /// The selected row's identity. A row's identity is its [`TreeRow::element_id`] —
    /// the item's stable [`ItemId`], or a problem file's path — never its position, which
    /// shifts as folders open and close. [`None`] means the keyboard has not moved yet.
    selected: Option<ElementId>,
    /// The list's scroll state, so a selection that moves off screen scrolls back into
    /// view ([`ui::VirtualList::track_scroll`]).
    scroll_handle: UniformListScrollHandle,
}

impl Navigation {
    /// No selection yet.
    pub(crate) fn new() -> Self {
        Self {
            selected: None,
            scroll_handle: UniformListScrollHandle::new(),
        }
    }

    /// The selected row's identity — what a row frame draws its selection against.
    pub(crate) fn selected_key(&self) -> Option<&ElementId> {
        self.selected.as_ref()
    }

    /// The list's scroll handle, for [`ui::VirtualList::track_scroll`].
    pub(crate) fn scroll_handle(&self) -> &UniformListScrollHandle {
        &self.scroll_handle
    }

    /// Where the row `key` sits in `rows`, if the rows the tree draws still hold it.
    pub(crate) fn index_of(&self, key: &ElementId, rows: &[TreeRow]) -> Option<usize> {
        rows.iter().position(|row| &row.element_id() == key)
    }

    /// Where the selection sits in `rows` — [`None`] while nothing is selected, and after
    /// a snapshot change dropped the selected row (which the arrows treat as "nothing
    /// selected yet").
    pub(crate) fn selected_index(&self, rows: &[TreeRow]) -> Option<usize> {
        self.selected
            .as_ref()
            .and_then(|key| self.index_of(key, rows))
    }

    /// Put the selection on the row `key` identifies and keep it in view.
    /// [`ScrollStrategy::Nearest`] scrolls only when the row is off screen.
    pub(crate) fn select(&mut self, key: ElementId, index: usize) {
        self.selected = Some(key);
        self.scroll_handle
            .scroll_to_item(index, ScrollStrategy::Nearest);
    }
}

impl CollectionsTree {
    /// Up: the row above the selection. With nothing selected it enters the list at its
    /// end, the way [`Self::select_next`] enters at its start. The arrows stop at the
    /// tree's ends instead of wrapping around them (`Decision:`): a tree has a top and a
    /// bottom, and wrapping hides where the list ends.
    pub(crate) fn select_previous(
        &mut self,
        _: &SelectPrevious,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selection(false, cx);
    }

    /// Down: the row under the selection — the first row when nothing is selected yet.
    pub(crate) fn select_next(
        &mut self,
        _: &SelectNext,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selection(true, cx);
    }

    /// Left: collapse the selected container, or — on a request, or on a container that
    /// is already closed — move the selection to its parent row (the tree behaviour
    /// Zed's project panel and the file explorers agree on).
    pub(crate) fn collapse_or_parent(
        &mut self,
        _: &Collapse,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.navigation.selected_index(self.rows()) else {
            return;
        };
        let Some(row) = self.rows().get(index).cloned() else {
            return;
        };
        let depth = row.depth();
        match row {
            TreeRow::Collection {
                id,
                is_expanded: true,
                ..
            }
            | TreeRow::Folder {
                id,
                is_expanded: true,
                ..
            } => self.set_expanded(id, false, cx),
            _ => {
                if depth == 0 {
                    // A root row has no parent to move to.
                    return;
                }
                // The parent of a row is the nearest row above it one level out: the
                // rows in between are its parent's other subtrees.
                let parent = (0..index).rev().find(|candidate| {
                    self.rows()
                        .get(*candidate)
                        .is_some_and(|row| row.depth() + 1 == depth)
                });
                if let Some(parent_index) = parent {
                    self.select_index(parent_index, cx);
                }
            }
        }
    }

    /// Right: expand the selected container, or — on one that is already open — move the
    /// selection to its first child row. A request is a leaf and a problem row has no
    /// children: there is nothing to open.
    pub(crate) fn expand_or_child(
        &mut self,
        _: &Expand,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.navigation.selected_index(self.rows()) else {
            return;
        };
        let Some(row) = self.rows().get(index).cloned() else {
            return;
        };
        let depth = row.depth();
        match row {
            TreeRow::Collection {
                id,
                is_expanded: false,
                ..
            }
            | TreeRow::Folder {
                id,
                is_expanded: false,
                ..
            } => self.set_expanded(id, true, cx),
            TreeRow::Collection { .. } | TreeRow::Folder { .. } => {
                let has_child = self
                    .rows()
                    .get(index + 1)
                    .is_some_and(|row| row.depth() == depth + 1);
                if has_child {
                    self.select_index(index + 1, cx);
                }
            }
            TreeRow::Request { .. } | TreeRow::Problem { .. } => {}
        }
    }

    /// Enter: open the selected request's tab. On a container it opens and closes the
    /// container instead — the one confirmation a tree row can make (`Decision:`). A
    /// problem row confirms nothing: its error is already on the row.
    pub(crate) fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle(cx).is_focused(window) {
            // A focused control inside the tree (a problem badge, a toolbar button) owns
            // Enter: letting the keystroke through is what turns it into that control's
            // click. Consuming it here left Enter dead on those controls.
            cx.propagate();
            return;
        }
        let Some(index) = self.navigation.selected_index(self.rows()) else {
            return;
        };
        let Some(row) = self.rows().get(index).cloned() else {
            return;
        };
        match row {
            TreeRow::Collection {
                id, is_expanded, ..
            }
            | TreeRow::Folder {
                id, is_expanded, ..
            } => self.set_expanded(id, !is_expanded, cx),
            TreeRow::Request { id, .. } => self.open_request(id, window, cx),
            TreeRow::Problem { .. } => {}
        }
    }

    /// One row's click: select it, and open it when it is a request — the one open path
    /// the keyboard's [`Self::activate`] shares (`Decision:` Postman opens a request on
    /// the first click). A container row selects only; its disclosure opens and closes it.
    pub(crate) fn click_row(
        &mut self,
        row_key: ElementId,
        request: Option<ItemId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.navigation.index_of(&row_key, self.rows()) {
            self.select_index(index, cx);
        }
        if let Some(id) = request {
            self.open_request(id, window, cx);
        }
    }

    /// Move the selection one row in `forward`'s direction, clamped at the tree's ends.
    fn move_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rows = self.rows();
        let last = match rows.len() {
            0 => return,
            length => length - 1,
        };
        let target = match self.navigation.selected_index(rows) {
            Some(index) if forward => (index + 1).min(last),
            Some(index) => index.saturating_sub(1),
            None if forward => 0,
            None => last,
        };
        self.select_index(target, cx);
    }

    /// Put the selection on the row at `index` and redraw.
    fn select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows().get(index) else {
            return;
        };
        let key = row.element_id();
        self.navigation.select(key, index);
        cx.notify();
    }

    /// Enter's open: the request's editor, through [`open_item`] — which opens the tab
    /// for its kind, or focuses the tab already showing it (REQ-UI-02). A kind with no
    /// editor in this build is named in a warning toast instead.
    pub(crate) fn open_request(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
        // The request the row names, straight out of the snapshot the rows came from.
        let Some(ItemBody::Request(request)) = self.snapshot.items.get(&id).map(|item| &item.body)
        else {
            // The row's file is gone since the last flatten; its story belongs to the
            // watcher.
            return;
        };
        if let Err(error) = open_item(request.clone(), window, cx) {
            show_open_error(&error, window, cx);
        }
    }
}

#[cfg(test)]
#[path = "navigation_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "navigation_restored_tab_tests.rs"]
mod restored_tab_tests;
