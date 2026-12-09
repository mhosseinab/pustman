//! The Git panel's branch switcher: the menu the panel's branch button opens,
//! anchored under it (Figma "SPEC · Git · Branch switcher", 100:5158, and the shipped
//! branch menu, 83:1596). A filter field over the local and remote branches; Up/Down move,
//! Enter switches, and typed text that names no branch offers "Create branch …" from the
//! current one. A failed switch is shown inline under the list and the menu stays open.
//!
//! The entry model — local and remote branches in one filtered list, a "create from the
//! query" entry when the query names no branch, a remote branch switched to by creating a
//! local tracking branch — is adapted from Zed's `crates/git_ui/src/branch_picker.rs`
//! (rev 0cc1ffb6b324165ec173a016c5548520c1eeb7ec, GPL-3.0-or-later, Copyright Zed
//! Industries), stripped of its worktree, pull-request, remote-management and delete
//! modes and drawn with our own `ui` tokens and `text_input` field. The picker only
//! chooses; the panel runs the git command through the crate's CLI wrapper.

use std::sync::Arc;

use gpui::{
    App, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Global,
    MouseButton, MouseDownEvent, MouseUpEvent, Role, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window,
};
use text_input::{TextInput, TextInputEvent};
use ui::prelude::*;

use crate::commands::Branch;

/// The key context the switcher answers Up, Down and Escape in; the filter field's own
/// `TextInput` context nests inside it and turns Enter into `Submitted`.
const KEY_CONTEXT: &str = "GitBranchPicker";

/// Board 100:5158's row pitch, for branch rows and section labels alike: the list is
/// virtualized, so every row is one height.
const ROW_HEIGHT_PX: f32 = 28.;
/// The filter field's box.
const FILTER_HEIGHT_PX: f32 = 28.;
/// How many rows show before the list scrolls.
const MAX_VISIBLE_ROWS: usize = 8;

/// Test hooks (`VisualTestContext::debug_bounds`).
pub(crate) const PICKER_SELECTOR: &str = "git-branch-picker";
pub(crate) const ERROR_SELECTOR: &str = "git-branch-picker-error";
pub(crate) const CREATE_SELECTOR: &str = "git-branch-picker-create";

/// What the user picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BranchChoice {
    /// Check out the local branch.
    Switch(String),
    /// Create a local branch tracking this remote branch and check it out.
    Track(String),
    /// Create this branch from the current one and check it out.
    Create(String),
}

/// What the switcher tells the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BranchPickerEvent {
    /// Run this choice; the menu stays open until the panel closes it.
    Confirmed(BranchChoice),
    /// Escape, an outside click or choosing the checked-out branch.
    Dismissed,
}

/// One selectable entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BranchEntry {
    Local { name: String, is_head: bool },
    Remote { name: String },
    Create { name: String },
}

impl BranchEntry {
    fn name(&self) -> &str {
        match self {
            Self::Local { name, .. } | Self::Remote { name } | Self::Create { name } => name,
        }
    }

    fn key(&self) -> ElementId {
        let kind = match self {
            Self::Local { .. } => "local",
            Self::Remote { .. } => "remote",
            Self::Create { .. } => "create",
        };
        ElementId::Name(format!("git-branch-{kind}-{}", self.name()).into())
    }
}

/// One drawn row: a section label or an entry (by its index in the entries).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DisplayRow {
    LocalLabel,
    RemoteLabel,
    Entry(usize),
}

/// The entries `query` keeps, in display order: "Create branch" first when the query
/// names no branch exactly, then the matching local branches (checked-out first), then
/// the matching remote ones. Matching is a case-insensitive substring.
pub(crate) fn filter_entries(local: &[Branch], remote: &[String], query: &str) -> Vec<BranchEntry> {
    let query = query.trim();
    let needle = query.to_lowercase();
    let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
    let mut entries = Vec::new();
    let named = local.iter().any(|branch| branch.name == query)
        || remote
            .iter()
            .any(|name| name == query || remote_short_name(name) == query);
    if !named && is_creatable_name(query) {
        entries.push(BranchEntry::Create {
            name: query.to_owned(),
        });
    }
    let heads = local.iter().filter(|branch| branch.is_head);
    let others = local.iter().filter(|branch| !branch.is_head);
    entries.extend(
        heads
            .chain(others)
            .filter(|branch| matches(&branch.name))
            .map(|branch| BranchEntry::Local {
                name: branch.name.clone(),
                is_head: branch.is_head,
            }),
    );
    entries.extend(
        remote
            .iter()
            .filter(|name| matches(name))
            .map(|name| BranchEntry::Remote { name: name.clone() }),
    );
    entries
}

/// A remote branch's name without its remote, as `git switch` would name the local
/// tracking branch: `origin/feature/payments` → `feature/payments`.
fn remote_short_name(name: &str) -> &str {
    name.split_once('/').map_or(name, |(_, short)| short)
}

/// Whether git could take `name` as a new branch; obvious rejects get no Create row.
fn is_creatable_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains("..")
        && !name.chars().any(char::is_whitespace)
}

/// The entry Enter picks first: the one the query names exactly, else the top one.
fn initial_selection(entries: &[BranchEntry], query: &str) -> usize {
    let query = query.trim();
    entries
        .iter()
        .position(|entry| match entry {
            BranchEntry::Local { name, .. } => name == query,
            BranchEntry::Remote { name } => name == query || remote_short_name(name) == query,
            BranchEntry::Create { .. } => false,
        })
        .unwrap_or(0)
}

/// Bumped on every branch switch the app makes; the status bar's branch item re-reads
/// when it changes, so its label follows the switch without waiting for a refocus.
pub(crate) struct BranchSwitched(u64);

impl Global for BranchSwitched {}

/// Tell every observer of [`BranchSwitched`] that HEAD moved.
pub(crate) fn announce_switch(cx: &mut App) {
    let count = cx
        .try_global::<BranchSwitched>()
        .map_or(0, |switched| switched.0);
    cx.set_global(BranchSwitched(count.wrapping_add(1)));
}

/// Marks the switcher's key bindings as installed.
struct KeysBound;

impl Global for KeysBound {}

/// The branch switcher.
pub(crate) struct BranchPicker {
    query: Entity<TextInput>,
    focus_handle: FocusHandle,
    local: Vec<Branch>,
    remote: Vec<String>,
    /// The checked-out branch, the "from …" a new branch starts at.
    current: Option<String>,
    entries: Vec<BranchEntry>,
    rows: Arc<Vec<DisplayRow>>,
    /// Each drawn row's element id, built with the rows rather than every frame.
    row_ids: Arc<Vec<ElementId>>,
    /// Each entry's click-target id, by entry index; built with the rows.
    click_ids: Arc<Vec<ElementId>>,
    selected: usize,
    /// git's message for the last failed switch, shown under the list.
    error: Option<SharedString>,
    /// A choice is running; the panel's command blocks another.
    busy: bool,
    outside_press_pending: bool,
    scroll_handle: UniformListScrollHandle,
    _subscription: Subscription,
}

impl BranchPicker {
    pub(crate) fn new(
        local: Vec<Branch>,
        remote: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if cx.try_global::<KeysBound>().is_none() {
            cx.set_global(KeysBound);
            cx.bind_keys([
                gpui::KeyBinding::new("down", SelectNext, Some(KEY_CONTEXT)),
                gpui::KeyBinding::new("up", SelectPrevious, Some(KEY_CONTEXT)),
                gpui::KeyBinding::new("escape", Cancel, Some(KEY_CONTEXT)),
            ]);
        }
        let query = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder(SharedString::new_static("Switch or create branch\u{2026}"))
                .without_focus_ring()
        });
        let subscription = cx.subscribe_in(&query, window, Self::on_query_event);
        let current = local
            .iter()
            .find(|branch| branch.is_head)
            .map(|branch| branch.name.clone());
        let mut picker = Self {
            query,
            focus_handle: cx.focus_handle(),
            local,
            remote,
            current,
            entries: Vec::new(),
            rows: Arc::new(Vec::new()),
            row_ids: Arc::new(Vec::new()),
            click_ids: Arc::new(Vec::new()),
            selected: 0,
            error: None,
            busy: false,
            outside_press_pending: false,
            scroll_handle: UniformListScrollHandle::new(),
            _subscription: subscription,
        };
        picker.update_entries(cx);
        picker
    }

    /// Focus the filter, so typing filters the moment the menu opens.
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.query.read(cx).focus_handle(cx), cx);
    }

    #[cfg(test)]
    pub(crate) fn entries(&self) -> &[BranchEntry] {
        &self.entries
    }

    #[cfg(test)]
    pub(crate) fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Show git's message for a failed switch under the list.
    pub(crate) fn set_error(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        self.error = error;
        self.busy = false;
        cx.notify();
    }

    fn update_entries(&mut self, cx: &mut Context<Self>) {
        let text = self.query.read(cx).text();
        self.entries = filter_entries(&self.local, &self.remote, &text);
        let mut rows = Vec::new();
        let mut last_section = None;
        for (index, entry) in self.entries.iter().enumerate() {
            let section = match entry {
                BranchEntry::Local { .. } => Some(DisplayRow::LocalLabel),
                BranchEntry::Remote { .. } => Some(DisplayRow::RemoteLabel),
                BranchEntry::Create { .. } => None,
            };
            if section.is_some() && section != last_section {
                rows.extend(section);
                last_section = section;
            }
            rows.push(DisplayRow::Entry(index));
        }
        let entry_ids: Vec<ElementId> = self.entries.iter().map(BranchEntry::key).collect();
        self.row_ids = Arc::new(
            rows.iter()
                .map(|row| match row {
                    DisplayRow::Entry(entry) => entry_ids
                        .get(*entry)
                        .cloned()
                        .unwrap_or_else(|| ElementId::from("git-branch-row")),
                    DisplayRow::RemoteLabel => ElementId::from("git-branch-remote-label"),
                    DisplayRow::LocalLabel => ElementId::from("git-branch-local-label"),
                })
                .collect(),
        );
        self.click_ids = Arc::new(
            entry_ids
                .iter()
                .map(|id| ElementId::Name(format!("git-branch-click-{id}").into()))
                .collect(),
        );
        self.rows = Arc::new(rows);
        self.selected = initial_selection(&self.entries, &text);
        let row = self
            .rows
            .iter()
            .position(|row| *row == DisplayRow::Entry(self.selected))
            .unwrap_or(0);
        self.scroll_handle.scroll_to_item(row, ScrollStrategy::Top);
        cx.notify();
    }

    fn on_query_event(
        &mut self,
        _query: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed => {
                self.error = None;
                self.update_entries(cx);
            }
            TextInputEvent::Submitted => self.confirm(window, cx),
        }
    }

    fn move_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.entries.len();
        if count == 0 {
            return;
        }
        let selected = self.selected.min(count - 1);
        self.selected = if forward {
            (selected + 1) % count
        } else {
            (selected + count - 1) % count
        };
        if let Some(row) = self
            .rows
            .iter()
            .position(|row| *row == DisplayRow::Entry(self.selected))
        {
            // Scroll only as far as needed to show the row; wrapping to the first entry
            // scrolls to the very top, so its section label shows with it.
            if self.selected == 0 {
                self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
            } else {
                self.scroll_handle
                    .scroll_to_item(row, ScrollStrategy::Nearest);
            }
        }
        cx.notify();
    }

    /// Enter or a click: the one path an entry is chosen by.
    pub(crate) fn confirm(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return;
        };
        let choice = match entry {
            BranchEntry::Local { is_head: true, .. } => {
                cx.emit(BranchPickerEvent::Dismissed);
                return;
            }
            BranchEntry::Local { name, .. } => BranchChoice::Switch(name),
            // `git switch --track` refuses when the local branch already exists.
            BranchEntry::Remote { name } => {
                let short = remote_short_name(&name);
                match self.local.iter().find(|branch| branch.name == short) {
                    Some(branch) if branch.is_head => {
                        cx.emit(BranchPickerEvent::Dismissed);
                        return;
                    }
                    Some(branch) => BranchChoice::Switch(branch.name.clone()),
                    None => BranchChoice::Track(name),
                }
            }
            BranchEntry::Create { name } => BranchChoice::Create(name),
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.emit(BranchPickerEvent::Confirmed(choice));
    }

    fn outside_press_released(
        &mut self,
        _: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Dismissed after the release's own clicks ran, so a click on the branch button
        // of an open menu closes it instead of reopening it (`ui::ContextMenu`'s shape).
        if std::mem::take(&mut self.outside_press_pending) {
            cx.defer_in(window, |_this, _window, cx| {
                cx.emit(BranchPickerEvent::Dismissed)
            });
        }
    }

    fn render_row(&self, row: DisplayRow, cx: &mut App) -> AnyElement {
        let colors = cx.theme().colors();
        let index = match row {
            DisplayRow::LocalLabel | DisplayRow::RemoteLabel => {
                let label = if row == DisplayRow::LocalLabel {
                    "LOCAL"
                } else {
                    "REMOTE"
                };
                return h_flex()
                    .h(px_to_rems(ROW_HEIGHT_PX))
                    .items_end()
                    .pb(DynamicSpacing::Base02.rems(cx))
                    .child(
                        Label::new(label)
                            .size(LabelSize::XSmall)
                            .weight(FontWeight::SEMIBOLD)
                            .color(Color::Muted),
                    )
                    .into_any_element();
            }
            DisplayRow::Entry(index) => index,
        };
        let Some(entry) = self.entries.get(index) else {
            return div().into_any_element();
        };
        let selected = index == self.selected;
        let (text, is_head) = match entry {
            BranchEntry::Local { name, is_head } => (name.clone(), *is_head),
            BranchEntry::Remote { name } => (name.clone(), false),
            BranchEntry::Create { name } => {
                (format!("Create branch \u{201c}{name}\u{201d}"), false)
            }
        };
        let is_create = matches!(entry, BranchEntry::Create { .. });
        let label = match entry {
            BranchEntry::Local {
                name,
                is_head: true,
            } => format!("{name}, current branch"),
            BranchEntry::Remote { name } => format!("{name}, remote branch"),
            _ => text.clone(),
        };
        h_flex()
            .id(entry.key())
            .when(is_create, |row| {
                row.debug_selector(|| CREATE_SELECTOR.to_owned())
            })
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(selected)
            .w_full()
            .min_w_0()
            .h(px_to_rems(ROW_HEIGHT_PX))
            .px(DynamicSpacing::Base04.rems(cx))
            .gap(DynamicSpacing::Base04.rems(cx))
            .rounded_sm()
            .cursor_pointer()
            // The pointer moves the selection (below), so one highlight serves both.
            .when(selected, |row| row.bg(colors.element_selected))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                // The check column (board 83:1596): the checked-out branch's mark, the
                // create row's plus, blank otherwise, so names line up.
                div().w(px_to_rems(16.)).flex_none().map(|column| {
                    if is_head {
                        column.child(
                            Icon::new(IconName::Check)
                                .size(IconSize::Small)
                                .color(Color::Default),
                        )
                    } else if is_create {
                        column.child(
                            Icon::new(IconName::Plus)
                                .size(IconSize::Small)
                                .color(Color::Muted),
                        )
                    } else {
                        column
                    }
                }),
            )
            .child(div().flex_1().min_w_0().child(Label::new(text).truncate()))
            .into_any_element()
    }
}

impl EventEmitter<BranchPickerEvent> for BranchPicker {}

impl Focusable for BranchPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.read(cx).focus_handle(cx)
    }
}

impl Render for BranchPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let rows = Arc::clone(&self.rows);
        let row_ids = Arc::clone(&self.row_ids);
        let click_ids = Arc::clone(&self.click_ids);
        let row_count = rows.len();
        let visible = row_count.clamp(1, MAX_VISIBLE_ROWS);
        let list = VirtualList::new(
            ElementId::from(&self.focus_handle),
            row_count,
            move |index| {
                row_ids
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| ElementId::from("git-branch-row"))
            },
            cx.processor(move |this, index: usize, _window, cx| {
                let Some(row) = rows.get(index).copied() else {
                    return div().into_any_element();
                };
                let element = this.render_row(row, cx);
                match row {
                    DisplayRow::Entry(entry) => div()
                        .id(click_ids
                            .get(entry)
                            .cloned()
                            .unwrap_or_else(|| ElementId::from("git-branch-click")))
                        .w_full()
                        // Hovering a row selects it, so the highlighted row is always
                        // the one Enter acts on.
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && this.selected != entry {
                                this.selected = entry;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.selected = entry;
                            this.confirm(window, cx);
                        }))
                        .child(element)
                        .into_any_element(),
                    _ => element,
                }
            }),
        )
        .track_scroll(self.scroll_handle.clone());
        let from = self
            .entries
            .first()
            .filter(|entry| matches!(entry, BranchEntry::Create { .. }))
            .and(self.current.clone());
        v_flex()
            .id("git-branch-picker")
            .debug_selector(|| PICKER_SELECTOR.to_owned())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .role(Role::Dialog)
            .aria_label("Switch branch")
            .font_ui(cx)
            .elevation_2(cx)
            .occlude()
            .w_full()
            .p(DynamicSpacing::Base04.rems(cx))
            .gap(DynamicSpacing::Base04.rems(cx))
            .rounded_sm()
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(true, cx)))
            .on_action(
                cx.listener(|this, _: &SelectPrevious, _, cx| this.move_selection(false, cx)),
            )
            .on_action(
                cx.listener(|_this, _: &Cancel, _, cx| cx.emit(BranchPickerEvent::Dismissed)),
            )
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, _| {
                this.outside_press_pending = true;
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::outside_press_released))
            .capture_any_mouse_up(cx.listener(Self::outside_press_released))
            .child(
                div()
                    .w_full()
                    .h(px_to_rems(FILTER_HEIGHT_PX))
                    .flex()
                    .items_center()
                    .bg(colors.editor_background)
                    .border_1()
                    .border_color(colors.border_focused)
                    .rounded_sm()
                    .child(div().flex_1().min_w_0().child(self.query.clone())),
            )
            .child(
                v_flex()
                    .id("git-branch-list")
                    .role(Role::ListBox)
                    .aria_label(SharedString::new_static("Branches"))
                    .w_full()
                    .h(px_to_rems(ROW_HEIGHT_PX * visible as f32))
                    .child(list),
            )
            .children(from.map(|from| {
                Label::new(format!("from {from}"))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
            }))
            .children(self.error.clone().map(|error| {
                div()
                    .id("git-branch-picker-error")
                    .debug_selector(|| ERROR_SELECTOR.to_owned())
                    .role(Role::Alert)
                    .aria_label(error.clone())
                    .w_full()
                    .px(DynamicSpacing::Base02.rems(cx))
                    .child(
                        Label::new(error)
                            .size(LabelSize::XSmall)
                            .color(Color::Error),
                    )
            }))
    }
}

#[cfg(test)]
#[path = "branch_picker_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "branch_picker_dismiss_tests.rs"]
mod dismiss_tests;
