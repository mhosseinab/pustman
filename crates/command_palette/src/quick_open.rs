//! Quick open (PRD REQ-UI-05, `Ctrl/Cmd-P`): a fuzzy finder over every request in the
//! open workspace — rows of "Collection / Folder / Name" with the request's method badge
//! — whose Enter opens the chosen request's tab (REQ-UI-02: one request owns one tab).
//!
//! `Decision:` the rows come from the open workspace's snapshot through
//! [`WorkspaceOpen`] — the state the app's open flows (`workspace::WorkspaceOpen`'s
//! folder dialog, launch reopen and `OpenRecent`, all landing in
//! [`WorkspaceOpen::open_folder`]) already install. Nothing here takes a hand-installed
//! input, so the shipped app lists what an opened folder actually holds and a window
//! with no open workspace is a state the user is told about (AGENTS.md › errors reach
//! the user), not an empty list.
//!
//! `Decision:` a row carries display text only — its id, its "Collection / Folder /
//! Name" path, its method badge and one cached lowercased sort key — never a clone of
//! the request behind it. Confirming reads the request from the snapshot as it is *then*
//! ([`open_request`]): the listing can outlive the snapshot it was built from (an
//! external change lands under an open picker, REQ-COLLAB-01), and opening that stale
//! clone would edit and send a request the workspace no longer holds.
//!
//! `Decision:` the display path is the chain of containers the `order` arrays name
//! (REQ-WSP-01) — the same parentage `collections_panel`'s tree draws — joined with
//! ` / `. It is derived here rather than reused because `collections_panel`'s
//! `parent_map`/`container_order` are that crate's internals and this crate may not
//! depend on it; folding the walk into `workspace_store` is a later refactor
//! folds both open paths into `request_editor::open_item`). Rows sort by their cached
//! lowercased path, so an empty query lists the workspace the way the tree names it and
//! two runs never reorder. Matching runs on the display text itself — the scorer is
//! case-insensitive and its camelCase word-start bonus must see the original casing.
//!
//! `Decision:` every request kind the snapshot holds is listed — a WebSocket or gRPC
//! file is still a request the user may be hunting — and confirming one opens it through
//! `request_editor::open_item`, the door `collections_panel`'s tree uses too: a kind
//! with no editor in this build is named in a warning toast, never silently ignored.
//!
//! `Decision:` the open tabs come first, most recently used first, whatever their
//! kind and saved or not — a draft is a request the user is hunting too. A tab
//! whose request the workspace holds is listed once, as its tab; an unsaved one shows
//! "Open tab · unsaved · <URL>" so four "Untitled GraphQL Request" tabs stay apart.
//! Choosing a tab row activates that tab — never a second one. Quick open always
//! opens: with nothing at all to list (or no workspace and no tabs) the picker draws
//! its empty state ([`EMPTY_MESSAGE`]) instead of a toast.

use std::collections::{BTreeMap, BTreeSet};

use api_model::{ItemId, Request};
use gpui::{AnyElement, App, Context, DismissEvent, ElementId, EntityId, SharedString, Window};
use request_editor::open_item::{RequestKind, activate_tab, open_item, show_open_error};
use ui::prelude::*;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{ItemBody, WorkspaceSnapshot};

use crate::fuzzy;
use crate::picker::{Picker, PickerDelegate};

#[cfg(test)]
#[path = "quick_open_tests.rs"]
mod tests;

/// What the picker says when there is nothing at all to list: no open request tab and
/// no saved request. `pub(crate)`: the tests pin it.
pub(crate) fn empty_message(cx: &App) -> String {
    let new_tab = if cx.platform_info().os == gpui::OperatingSystem::Mac {
        "Cmd+T"
    } else {
        "Ctrl+T"
    };
    format!("No requests yet. Create one with {new_tab} or import a collection.")
}

/// The secondary text of an open tab whose request is not saved in the workspace.
const UNSAVED_DETAIL: &str = "Open tab · unsaved";

/// The secondary text of an open tab whose request the workspace holds.
const OPEN_TAB_DETAIL: &str = "Open tab";

/// The detail of a request no collection's `order` chain reaches — the tree draws it as
/// an orphan, so its path is cut short (or empty) and the row says why.
const NOT_IN_A_COLLECTION_DETAIL: &str = "Not in a collection";

/// What confirming a request the workspace no longer holds shows: the row was listed
/// from a snapshot that has since been replaced. `pub(crate)`: the tests pin it.
pub(crate) fn gone_message(display: &str) -> String {
    format!("{display} is no longer in the workspace — it may have been deleted or renamed")
}

/// What choosing a row does: open a saved request, or activate an open tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickOpenTarget {
    /// A saved request no tab shows yet, by its stable [`ItemId`].
    Request(ItemId),
    /// An open tab in the center pane, by its item entity.
    Tab(EntityId),
}

/// One request the picker offers: its identity and the display text its row draws —
/// the "Collection / Folder / Name" path, the method badge, and the lowercased key the
/// rows sort by. The request itself is never carried (see the module docs).
pub struct QuickOpenEntry {
    /// What choosing the row does — also the row's element id.
    pub target: QuickOpenTarget,
    /// "Collection / Folder / Name" for a saved request, the tab's title for an unsaved
    /// one — what the row shows first and what the query matches.
    pub display: String,
    /// The muted text after the title: "Open tab", or "Open tab · unsaved · <URL>";
    /// "Not in a collection" (after "Open tab · " for an open one) for a saved request no
    /// collection reaches; empty for any other saved request with no tab.
    pub detail: String,
    /// The method badge text: the HTTP verb, or the `type` tag of a kind this build does
    /// not model.
    pub method: String,
    /// [`Self::display`], lowercased once: the rows' sort key (and the reason the sort
    /// never re-lowercases per comparison).
    pub key: String,
    /// What the query matches, in its original casing (the scorer's camelCase bonus
    /// needs it): the display text, plus the URL for an unsaved tab.
    pub haystack: String,
}

/// The delegate behind quick open: the workspace's requests, fuzzy-filtered by
/// [`fuzzy`] against the query, opened in their tabs on confirm.
pub struct QuickOpenDelegate {
    entries: Vec<QuickOpenEntry>,
    /// Indices into `entries`, in rank order — what the list draws.
    matches: Vec<usize>,
    selected: usize,
    /// What the picker says with nothing at all to list ([`empty_message`]).
    empty_message: SharedString,
}

impl QuickOpenDelegate {
    /// Quick open over `entries` (see [`request_entries`]); `empty_message` is drawn
    /// when there are none.
    pub fn new(entries: Vec<QuickOpenEntry>, empty_message: SharedString) -> Self {
        let matches = (0..entries.len()).collect();
        Self {
            entries,
            matches,
            selected: 0,
            empty_message,
        }
    }

    /// The entries behind the rows the list draws, top first.
    pub fn listed(&self) -> Vec<&QuickOpenEntry> {
        self.matches
            .iter()
            .filter_map(|entry_index| self.entries.get(*entry_index))
            .collect()
    }

    /// The entry behind match `index`, if there is one.
    fn entry_at(&self, index: usize) -> Option<&QuickOpenEntry> {
        self.matches
            .get(index)
            .and_then(|entry_index| self.entries.get(*entry_index))
    }
}

/// The fixed method column, so every path starts at one x. Board 24:2318 draws 52 px
/// (`DELETE` plus air); the tab list widens it to 72 px so the kind badges of open tabs
/// ("WebSocket", "Socket.IO") fit untruncated — a logged departure from the board.
const METHOD_COLUMN_PX: f32 = 72.;

impl PickerDelegate for QuickOpenDelegate {
    fn match_count(&self) -> usize {
        self.matches.len()
    }

    fn selected_index(&self) -> usize {
        self.selected
    }

    fn set_selected_index(&mut self, index: usize, cx: &mut Context<Picker<Self>>) {
        self.selected = index;
        cx.notify();
    }

    fn update_matches(&mut self, query: &str, cx: &mut Context<Picker<Self>>) {
        self.matches = fuzzy::rank(
            query,
            self.entries.iter().map(|entry| entry.haystack.as_str()),
        )
        .into_iter()
        .map(|string_match| string_match.candidate_index)
        .collect();
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(entry) = self.entry_at(self.selected) else {
            return;
        };
        let target = entry.target;
        let display = entry.display.clone();
        // Dismiss first: the modal layer restores focus as it goes. The open runs one
        // effect later (`Window::defer`, the shape `crate::palette` dispatches with), so
        // it lands against the restored focus and the tab keeps it — and it reads the
        // request from the snapshot as it is then, never from this listing (see the
        // module docs).
        cx.emit(DismissEvent);
        window.defer(cx, move |window, cx| match target {
            QuickOpenTarget::Request(id) => open_request(id, display, window, cx),
            QuickOpenTarget::Tab(entity_id) => activate_tab(entity_id, window, cx),
        });
    }

    fn dismissed(&mut self, _window: &mut Window, _cx: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        index: usize,
        _selected: bool,
        _window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let Some(entry) = self.entry_at(index) else {
            return div().into_any_element();
        };
        let display = entry.display.clone();
        let row_id = target_id(entry.target);
        let tooltip = if entry.detail.is_empty() {
            display.clone()
        } else {
            format!("{display} — {}", entry.detail)
        };
        h_flex()
            .w_full()
            .min_w_0()
            .gap(DynamicSpacing::Base08.rems(cx))
            .child(
                div()
                    .id(format!("quick-open-method-{row_id}"))
                    .flex_none()
                    .w(px_to_rems(METHOD_COLUMN_PX))
                    .min_w_0()
                    .child(
                        Label::new(entry.method.clone())
                            .size(LabelSize::Small)
                            .content_font()
                            .truncate()
                            .color(method_color(&entry.method, cx)),
                    ),
            )
            .child(
                h_flex()
                    .id(format!("quick-open-path-{row_id}"))
                    .min_w_0()
                    .flex_1()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .tooltip(Tooltip::text(tooltip).builder())
                    .child(div().min_w_0().child(Label::new(display).truncate()))
                    .when(!entry.detail.is_empty(), |row| {
                        row.child(
                            div().min_w_0().flex_1().child(
                                Label::new(entry.detail.clone())
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .truncate(),
                            ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn match_key(&self, index: usize) -> ElementId {
        // The request's [`ItemId`] is the row's identity — never its rank, which the
        // query changes.
        self.entry_at(index)
            .map(|entry| ElementId::from(format!("quick-open-item-{}", target_id(entry.target))))
            .unwrap_or_else(|| ElementId::from("quick-open-row"))
    }

    fn placeholder_text(&self) -> SharedString {
        SharedString::new_static("Search requests")
    }

    fn empty_message(&self) -> SharedString {
        if self.entries.is_empty() {
            self.empty_message.clone()
        } else {
            SharedString::new_static("No matches")
        }
    }
}

/// A row's stable id text: the request's [`ItemId`], or the tab's entity id.
fn target_id(target: QuickOpenTarget) -> String {
    match target {
        QuickOpenTarget::Request(id) => format!("request-{id}"),
        QuickOpenTarget::Tab(entity_id) => format!("tab-{entity_id}"),
    }
}

/// Open `id`'s request through [`open_item`] — its kind's editor, or the tab already
/// showing it — reading the request from the workspace's snapshot as it is NOW (see the
/// module docs). A request the workspace no longer holds, or one of a kind this build
/// has no editor for, is named in a warning toast and nothing opens (AGENTS.md › errors
/// reach the user).
fn open_request(id: ItemId, display: String, window: &mut Window, cx: &mut App) {
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        // Quick open runs inside a workspace window; without one there is no pane to
        // open a tab in.
        return;
    };
    let opener = WorkspaceOpen::for_window(workspace.entity_id(), cx);
    let located = opener.as_ref().and_then(|opener| {
        let snapshot = opener.read(cx).snapshot()?;
        match snapshot.items.get(&id).map(|item| &item.body) {
            Some(ItemBody::Request(request)) => Some(request.clone()),
            _ => None,
        }
    });
    let Some(request) = located else {
        workspace.update(cx, |workspace, cx| {
            workspace.show_toast(gone_message(&display), Severity::Warning, None, cx);
        });
        return;
    };
    if let Err(error) = open_item(request, window, cx) {
        show_open_error(&error, window, cx);
    }
}

/// The workspace's requests as quick open's rows: every request the snapshot holds, with
/// the "Collection / Folder / Name" path its containers order it under (see the module
/// docs), sorted by that path. The rows carry display text only — no request bodies.
fn request_entries(snapshot: &WorkspaceSnapshot) -> Vec<QuickOpenEntry> {
    // Which container orders each item — what "the item's parent" means here. A child
    // two parents both claim (a merge artifact) keeps the first, in id order.
    let mut parents: BTreeMap<ItemId, ItemId> = BTreeMap::new();
    for (id, item) in &snapshot.items {
        for child in container_order(&item.body) {
            parents.entry(*child).or_insert(*id);
        }
    }
    let mut entries: Vec<QuickOpenEntry> = snapshot
        .items
        .iter()
        .filter_map(|(id, item)| match &item.body {
            ItemBody::Request(request) => Some((*id, item.name(), request)),
            _ => None,
        })
        .map(|(id, name, request)| {
            let (mut display, in_a_collection) = container_path(id, &parents, snapshot);
            if !display.is_empty() {
                display.push_str(" / ");
            }
            display.push_str(&name);
            let method = method_badge(request);
            let key = display.to_lowercase();
            let detail = if in_a_collection {
                String::new()
            } else {
                NOT_IN_A_COLLECTION_DETAIL.to_owned()
            };
            QuickOpenEntry {
                target: QuickOpenTarget::Request(id),
                haystack: display.clone(),
                display,
                method,
                detail,
                key,
            }
        })
        .collect();
    // `items` iterates in id order and the sort is stable, so full ties keep id order.
    entries.sort_by(|left, right| {
        left.key
            .cmp(&right.key)
            .then_with(|| left.display.cmp(&right.display))
    });
    entries
}

/// The names of `id`'s container chain, outermost first ("Collection / Folder"), and
/// whether that chain reaches a collection. A request no container's `order` claims is a
/// root of its own (the merge artifact the tree draws as an orphan), so its path is
/// empty and its name stands alone; a chain that ends at a folder nothing claims, or in
/// a cycle, is cut short there. Either way the second value is `false`, so the row can
/// say the request is not in a collection instead of passing for a shorter path.
fn container_path(
    id: ItemId,
    parents: &BTreeMap<ItemId, ItemId>,
    snapshot: &WorkspaceSnapshot,
) -> (String, bool) {
    let mut segments = Vec::new();
    let mut current = id;
    let mut walked = BTreeSet::new();
    let mut in_a_collection = false;
    while let Some(parent) = parents.get(&current) {
        // A cycle with no entrance (a rename/rename merge artifact) must not spin.
        if !walked.insert(*parent) {
            break;
        }
        match snapshot
            .items
            .get(parent)
            .map(|item| (&item.body, item.name()))
        {
            Some((ItemBody::Collection(_), name)) => {
                segments.push(name);
                in_a_collection = true;
                break;
            }
            Some((ItemBody::Folder(_), name)) => segments.push(name),
            _ => break,
        }
        current = *parent;
    }
    segments.reverse();
    (segments.join(" / "), in_a_collection)
}

/// The child ids a container orders (REQ-WSP-01) — the same arrays
/// `collections_panel`'s tree flattens; see the module docs on why the walk lives here.
fn container_order(body: &ItemBody) -> &[ItemId] {
    match body {
        ItemBody::Collection(collection) => &collection.order,
        ItemBody::Folder(folder) => &folder.order,
        _ => &[],
    }
}

/// The method badge text of a request: its HTTP method, or the `type` tag of a request
/// kind this build does not model — a WebSocket or gRPC file still says what it is (the
/// text `collections_panel`'s tree badges the same rows with).
fn method_badge(request: &Request) -> String {
    match request {
        Request::Http(request) => request.method.as_str().to_owned(),
        // The kind's UI name — the badge its open tab's row carries too.
        other => match RequestKind::of(other) {
            Some(kind) => kind.label().to_owned(),
            None => other.type_tag().to_owned(),
        },
    }
}

/// One open request tab, as [`listing`] reads it from the center pane.
pub(crate) struct OpenTab {
    pub(crate) entity_id: EntityId,
    pub(crate) title: String,
    pub(crate) badge: String,
    pub(crate) url: String,
    pub(crate) request_id: Option<ItemId>,
}

/// The center pane's request tabs, most recently used first. Tabs that are not
/// requests (an environment editor, …) report no search summary and are left out.
fn open_tabs(workspace: &Workspace, cx: &App) -> Vec<OpenTab> {
    workspace
        .center_pane()
        .read(cx)
        .items_by_recency()
        .into_iter()
        .filter_map(|item| {
            let summary = item.search_summary(cx)?;
            Some(OpenTab {
                entity_id: item.entity_id(),
                title: item.tab_title(cx).to_string(),
                badge: summary.badge.to_string(),
                url: summary.url.to_string(),
                request_id: item
                    .persistent_id(cx)
                    .and_then(|id| id.parse::<ItemId>().ok()),
            })
        })
        .collect()
}

/// Quick open's rows: the open tabs first, most recently used first, then the saved
/// requests no tab shows, sorted by path (see the module docs).
pub(crate) fn listing(
    tabs: Vec<OpenTab>,
    snapshot: Option<&WorkspaceSnapshot>,
) -> Vec<QuickOpenEntry> {
    let mut saved = snapshot.map(request_entries).unwrap_or_default();
    let mut entries = Vec::with_capacity(tabs.len() + saved.len());
    for tab in tabs {
        let saved_index = tab.request_id.and_then(|request_id| {
            saved
                .iter()
                .position(|entry| entry.target == QuickOpenTarget::Request(request_id))
        });
        let entry = match saved_index {
            Some(index) => {
                let saved_entry = saved.remove(index);
                let detail = if saved_entry.detail.is_empty() {
                    OPEN_TAB_DETAIL.to_owned()
                } else {
                    format!("{OPEN_TAB_DETAIL} · {}", saved_entry.detail)
                };
                QuickOpenEntry {
                    target: QuickOpenTarget::Tab(tab.entity_id),
                    detail,
                    ..saved_entry
                }
            }
            None => {
                let url = if tab.url.trim().is_empty() {
                    "no URL"
                } else {
                    tab.url.as_str()
                };
                let detail = format!("{UNSAVED_DETAIL} · {url}");
                let haystack = format!("{} {url}", tab.title);
                let key = haystack.to_lowercase();
                QuickOpenEntry {
                    target: QuickOpenTarget::Tab(tab.entity_id),
                    display: tab.title,
                    method: tab.badge,
                    detail,
                    key,
                    haystack,
                }
            }
        };
        entries.push(entry);
    }
    entries.append(&mut saved);
    entries
}

/// Wire quick open to `quick_open::Toggle` (PRD REQ-UI-05): list the open workspace's
/// requests over the active workspace — or close it, [`Workspace::toggle_modal`] toggles.
pub fn init(cx: &mut App) {
    cx.on_action(toggle_quick_open);
}

/// Open quick open in the active window. `quick_open::Toggle` reaches this through
/// GPUI's app-level action listeners; like `crate::palette`'s toggle it is deferred,
/// because the dispatch happens inside the window's own update and a window cannot be
/// updated while it is on the update stack.
fn toggle_quick_open(_: &pustman_actions::quick_open::Toggle, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    cx.defer(move |cx| {
        match window_handle.update(cx, |root, window, cx| {
            let Ok(workspace_handle) = root.downcast::<Workspace>() else {
                return;
            };
            // Read from what the app already installs: this window's [`WorkspaceOpen`],
            // whose snapshot the open flows fill (see the module docs), and its pane.
            let tabs = open_tabs(workspace_handle.read(cx), cx);
            let opener = WorkspaceOpen::for_window(workspace_handle.entity_id(), cx);
            let snapshot = opener
                .as_ref()
                .and_then(|opener| opener.read(cx).snapshot());
            let entries = listing(tabs, snapshot);
            let empty = SharedString::from(empty_message(cx));
            workspace_handle.update(cx, |workspace, cx| {
                workspace.toggle_modal(window, cx, |window, cx| {
                    Picker::new(QuickOpenDelegate::new(entries, empty), window, cx)
                });
            });
        }) {
            Ok(()) => {}
            // The window closed between the keystroke and this callback: there is no
            // workspace left to list requests for and nobody left to tell. The discard
            // is spelled out, not a result dropped on the floor.
            Err(_window_gone) => {}
        }
    });
}

#[cfg(test)]
#[path = "quick_open_open_tabs_tests.rs"]
mod open_tabs_tests;

#[cfg(test)]
#[path = "quick_open_orphan_tests.rs"]
mod orphan_tests;
