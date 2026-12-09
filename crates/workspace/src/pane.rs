//! The center pane: the region open items live in (PRD §3, REQ-UI-02). It holds one tab
//! per item — the tab strip and its close, pin and reorder behaviour live in
//! [`crate::pane_tabs`] — knows which item is active, and shows [`Welcome`] when it
//! holds none.

use gpui::{
    AnyView, App, Context, Entity, EntityId, FocusHandle, Focusable, IntoElement, ParentElement,
    Render, Subscription, Window,
};
use ui::prelude::*;

use crate::item::{AnyViewItem, ItemHandle};
use crate::new_menu::NewMenu;
use crate::pane_tabs::PaneTab;
use crate::tab_menu::{BulkClose, TabMenu};
use crate::welcome::Welcome;

/// The pane's stable element id: fixed, one singleton region of the shell.
const PANE_ID: &str = "center-pane";

/// The items the workspace is showing as tabs, and which of them is active.
pub struct Pane {
    // Crate-visible so the tab methods in [`crate::pane_tabs`] can extend this struct
    // from a sibling module.
    pub(crate) tabs: Vec<PaneTab>,
    pub(crate) active_id: Option<EntityId>,
    /// Tab items, most recently activated first — quick open's order (REQ-UI-05). May
    /// still name a closed tab; [`Self::items_by_recency`] filters to the open ones.
    pub(crate) recency: Vec<EntityId>,
    pub(crate) tab_bar: Entity<TabBar>,
    pub(crate) welcome: Entity<Welcome>,
    /// The "+" at the end of the tab strip and the "New" menu it opens (REQ-UI-03).
    pub(crate) new_menu: Entity<NewMenu>,
    pub(crate) _tab_bar_subscription: Subscription,
    /// The right-click menu on a tab, while it is open ([`crate::tab_menu`]).
    pub(crate) tab_menu: Option<TabMenu>,
    /// A bulk close waiting on one tab's unsaved-changes prompt ([`crate::tab_menu`]).
    pub(crate) pending_bulk_close: Option<BulkClose>,
    /// Where focus lands when a closed tab took the focused field with it, so it never
    /// stays on a field that is no longer drawn.
    pub(crate) focus_handle: FocusHandle,
}

impl Pane {
    /// An empty pane — it draws its [`Welcome`] empty state until an item is added.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let tab_bar = cx.new(TabBar::new);
        let _tab_bar_subscription = cx.subscribe(&tab_bar, Self::on_tab_bar_event);
        Self {
            tabs: Vec::new(),
            active_id: None,
            recency: Vec::new(),
            tab_bar,
            welcome: cx.new(Welcome::new),
            new_menu: cx.new(NewMenu::new),
            _tab_bar_subscription,
            tab_menu: None,
            pending_bulk_close: None,
            focus_handle: cx.focus_handle(),
        }
    }

    /// Add a plain view to the pane as a tab. The added item becomes the active one.
    pub fn add_item(&mut self, item: impl Into<AnyView>, cx: &mut Context<Self>) {
        self.push_tab(Box::new(AnyViewItem::new(item.into())), None, cx);
    }

    /// The item entities this pane holds as tabs, in tab order.
    pub fn item_ids(&self) -> Vec<EntityId> {
        self.tabs.iter().map(|tab| tab.handle.entity_id()).collect()
    }

    /// The items this pane holds as tabs, in tab order — how a feature crate finds a tab
    /// of its own item type (`to_any_view().downcast()`) to activate instead of opening a
    /// second one.
    pub fn items(&self) -> impl Iterator<Item = &dyn ItemHandle> {
        self.tabs.iter().map(|tab| tab.handle.as_ref())
    }

    /// The items this pane holds as tabs, most recently activated first; a tab never
    /// activated sorts after those, in tab order.
    pub fn items_by_recency(&self) -> Vec<&dyn ItemHandle> {
        let mut ordered: Vec<&dyn ItemHandle> = self
            .recency
            .iter()
            .filter_map(|entity_id| {
                self.tabs
                    .iter()
                    .find(|tab| tab.handle.entity_id() == *entity_id)
                    .map(|tab| tab.handle.as_ref())
            })
            .collect();
        for tab in &self.tabs {
            if !self.recency.contains(&tab.handle.entity_id()) {
                ordered.push(tab.handle.as_ref());
            }
        }
        ordered
    }

    /// The item that is showing, if the pane holds any.
    pub fn active_item(&self) -> Option<&dyn ItemHandle> {
        self.tabs
            .iter()
            .find(|tab| self.active_id == Some(tab.handle.entity_id()))
            .map(|tab| tab.handle.as_ref())
    }

    /// The index of the item that is showing.
    pub fn active_index(&self) -> usize {
        self.active_position().unwrap_or(0)
    }

    /// Show the item at `index`; an index past the end is ignored.
    pub fn set_active_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let entity_id = match self.tabs.get(index) {
            Some(tab) => tab.handle.entity_id(),
            None => return,
        };
        self.activate_item(entity_id, cx);
    }

    /// Whether the keyboard is on this pane's tab strip, where a command for the active
    /// item (Save) still means that item.
    pub fn tab_strip_focused(&self, window: &Window, cx: &App) -> bool {
        self.tab_bar
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    }
}

impl Render for Pane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_menu = self.tab_menu_overlay(cx);
        let active_view = self.active_item().map(|item| item.to_any_view());
        v_flex()
            .id(PANE_ID)
            .track_focus(&self.focus_handle)
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(ElevationIndex::Surface.bg(cx))
            // The tab strip only exists while the pane holds tabs; the empty state is
            // the Welcome item this pane owns, not a tab.
            .children((!self.tabs.is_empty()).then(|| {
                h_flex()
                    .key_context(crate::tab_menu::TAB_STRIP_CONTEXT)
                    .on_action(cx.listener(Self::show_tab_menu))
                    .bg(cx.theme().colors().tab_bar_background)
                    // Board 13:610: the "+" sits right after the last tab, and the
                    // strip's empty rest is a spacer; the tabs still shrink before it.
                    // Past their minimum width the bar scrolls, and "+" (flex_none) never
                    // slides under or past them.
                    .w_full()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_shrink(1.)
                            .child(self.tab_bar.clone()),
                    )
                    .child(self.new_menu.clone())
                    .child(div().flex_1())
            }))
            // The item gets the height left under the tab strip and no more: without
            // `min_h_0` a tall item (the Settings form) squeezes the strip and pushes
            // its own top out of view instead of scrolling inside.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .map(|this| match active_view {
                        Some(item) => this.child(item),
                        None => this.child(self.welcome.clone()),
                    }),
            )
            .children(tab_menu)
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "pane_strip_overflow_tests.rs"]
mod strip_overflow_tests;
