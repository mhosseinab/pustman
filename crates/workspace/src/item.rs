//! The [`Item`] trait — what a pane tab's content must be — and the type-erased
//! [`ItemHandle`] the pane stores one of per tab, so one pane can hold items of
//! different types behind one interface.

use gpui::{AnyView, App, Context, Entity, EntityId, Render, SharedString, Window};

/// An item's answer to [`Item::ask_before_window_close`]: `true` lets the window close
/// (the item saved or discarded), `false` keeps it open (the user cancelled, or the save
/// failed). Called at most once.
pub type WindowCloseAnswer = Box<dyn FnOnce(bool, &mut App)>;

/// What quick open (REQ-UI-05) shows for an open tab beside its title: the kind badge
/// the request's rows draw (its HTTP method, or its kind tag) and the URL it targets —
/// what tells four "Untitled GraphQL Request" tabs apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSummary {
    /// The method badge: the HTTP verb, or the request kind's tag (`graphql`, …).
    pub badge: SharedString,
    /// The URL the request targets; empty when none is set yet.
    pub url: SharedString,
}

/// What can live in a pane tab: anything that renders and can tell the tab strip its
/// title and whether it holds unsaved changes (REQ-UI-02).
pub trait Item: Render {
    /// The title the item's tab shows.
    fn tab_title(&self, cx: &App) -> SharedString;

    /// Whether the item has unsaved changes — the tab shows the dirty dot.
    fn is_dirty(&self, _cx: &App) -> bool {
        false
    }

    /// The item's draft as text, the hook the workspace store will persist open tabs
    /// through. `None` when there is nothing to persist.
    fn serialize_draft(&self, _cx: &App) -> Option<String> {
        None
    }

    /// The id the workspace store keeps this item's tab under across restarts
    /// ([`crate::Restore`], PRD REQ-UI-02). `None` marks a session-only item — its tab is
    /// never restored (the [`crate::Welcome`] empty state lives here).
    fn persistent_id(&self, _cx: &App) -> Option<SharedString> {
        None
    }

    /// What quick open lists this tab with. `None` keeps the tab out of quick open —
    /// only request tabs are searched there.
    fn search_summary(&self, _cx: &App) -> Option<SearchSummary> {
        None
    }

    /// Asked before the tab closes from its close button or `CloseTab`. `true` lets the
    /// close go ahead now. `false` means the item has taken the close over — it asks the
    /// user (Save, Discard or Cancel) and closes its own tab through
    /// [`crate::Pane::close_tab`] once they answer.
    fn can_close(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> bool
    where
        Self: Sized,
    {
        true
    }

    /// Asked when the window (and with the last window, the app) is about to close
    /// while this session-only item is dirty: its unsaved changes would be lost with it.
    /// The item asks the user (Save, Discard or Cancel) and calls `answer` once they did.
    /// The default lets the close go ahead.
    fn ask_before_window_close(
        &mut self,
        answer: WindowCloseAnswer,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        Self: Sized,
    {
        answer(true, cx);
    }
}

/// A type-erased [`Item`] handle: what [`crate::Pane`] stores one of per tab.
///
/// Implemented for `Entity<T: Item>` and for [`AnyViewItem`] (the plain-view path
/// `Pane::add_item` takes), so both end up in the same tab strip.
pub trait ItemHandle {
    /// The item entity's stable id — a tab's element id comes from this, never from the
    /// tab's index.
    fn entity_id(&self) -> EntityId;

    /// The item as a view, for the pane to render.
    fn to_any_view(&self) -> AnyView;

    /// The title the item's tab shows.
    fn tab_title(&self, cx: &App) -> SharedString;

    /// Whether the item's tab shows the dirty dot.
    fn is_dirty(&self, cx: &App) -> bool;

    /// The item's draft as text, for persisting open tabs.
    fn serialize_draft(&self, cx: &App) -> Option<String>;

    /// The id the workspace store keeps this item's tab under across restarts; `None`
    /// marks a session-only tab that is never restored.
    fn persistent_id(&self, _cx: &App) -> Option<SharedString> {
        None
    }

    /// What quick open lists the tab with ([`Item::search_summary`]).
    fn search_summary(&self, _cx: &App) -> Option<SearchSummary> {
        None
    }

    /// Ask the item whether its tab may close now ([`Item::can_close`]).
    fn request_close(&self, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }

    /// Ask the item before its window closes ([`Item::ask_before_window_close`]).
    fn ask_before_window_close(
        &self,
        answer: WindowCloseAnswer,
        _window: &mut Window,
        cx: &mut App,
    ) {
        answer(true, cx);
    }
}

impl<T: Item> ItemHandle for Entity<T> {
    fn entity_id(&self) -> EntityId {
        Entity::entity_id(self)
    }

    fn to_any_view(&self) -> AnyView {
        self.clone().into()
    }

    fn tab_title(&self, cx: &App) -> SharedString {
        self.read(cx).tab_title(cx)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.read(cx).is_dirty(cx)
    }

    fn serialize_draft(&self, cx: &App) -> Option<String> {
        self.read(cx).serialize_draft(cx)
    }

    fn persistent_id(&self, cx: &App) -> Option<SharedString> {
        self.read(cx).persistent_id(cx)
    }

    fn search_summary(&self, cx: &App) -> Option<SearchSummary> {
        self.read(cx).search_summary(cx)
    }

    fn request_close(&self, window: &mut Window, cx: &mut App) -> bool {
        self.update(cx, |item, cx| item.can_close(window, cx))
    }

    fn ask_before_window_close(
        &self,
        answer: WindowCloseAnswer,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.update(cx, |item, cx| {
            item.ask_before_window_close(answer, window, cx)
        });
    }
}

/// The plain-view path [`crate::Pane::add_item`] takes: a view that is not an [`Item`]
/// still gets a tab — titled "Untitled", never dirty, nothing to serialize.
pub struct AnyViewItem {
    view: AnyView,
}

impl AnyViewItem {
    /// Wrap a plain view as a tab's content.
    pub fn new(view: AnyView) -> Self {
        Self { view }
    }
}

impl ItemHandle for AnyViewItem {
    fn entity_id(&self) -> EntityId {
        self.view.entity_id()
    }

    fn to_any_view(&self) -> AnyView {
        self.view.clone()
    }

    fn tab_title(&self, _cx: &App) -> SharedString {
        SharedString::new_static("Untitled")
    }

    fn is_dirty(&self, _cx: &App) -> bool {
        false
    }

    fn serialize_draft(&self, _cx: &App) -> Option<String> {
        None
    }
}
