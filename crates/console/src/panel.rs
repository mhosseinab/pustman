//! The Console panel (REQ-CON-02, REQ-CON-03, REQ-UI-04): the bottom-dock view over
//! [`ConsoleStore`] — a virtualized entry list with level, protocol and text filters,
//! clear and pause, and the raw request/response of the expanded entry (REQ-CON-03).
//!
//! `Decision:` the panel answers `pustman_actions::console::Clear` and
//! `pustman_actions::console::Pause` under the `"Console"` key context. There is no
//! `console::Focus` action in `pustman_actions`, so focus lands through the dock's selector entry instead; and
//! `workspace::ToggleConsole` stays answered by `Workspace::toggle_console` alone — a
//! second handler here would fight it over the dock's visibility.
//!
//! `Decision:` Clear (button or action) asks first in a [`ui::ConfirmPopover`] at the
//! Clear button: Cancel takes focus, Escape or a click outside keeps every entry.
//!
//! `Decision:` every list row is the same height (GPUI's `uniform_list` lays rows out at
//! one measured height), so the expanded entry's raw text renders in a details region
//! below the list instead of growing one row.
//!
//! `Decision:` the level filter is one segmented control — [`ui::TabBar::segmented()`],
//! the switch `response_viewer`'s Pretty/Raw/Hex/Preview control draws — and Pause is an
//! icon button whose tooltip is its name, not four text chips and a text button (S02/R02
//! for the workbench control, S26/R26 for the selected state and the icon-only control's
//! accessible name). `panel_toolbar_tests.rs` pins both.
//!
//! A row's element id is its entry's store id ([`crate::ConsoleEntryId`]) —
//! never its row position, which an eviction from the ring buffer would shift (the
//! `history_panel` row-id rule). The id is also what the row's focus handle hangs off, so
//! keyboard focus follows its entry through pushes, evictions and filter changes.

use std::collections::{HashMap, HashSet, VecDeque};

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use api_model::MASK;
use gpui::{AppContext, ElementId, Entity, FocusHandle, Focusable, Role, Subscription};
use pustman_actions::console::{Clear, ExportHar, Pause};
use text_input::{TextInput, TextInputEvent};
use ui::prelude::*;
use workspace::{DockPosition, Panel, Workspace};

use crate::har_export_dialog::HarExportDialog;
use crate::{ConsoleEntry, ConsoleEntryId, ConsoleLevel, ConsoleStore};

/// The panel's dock id and the key context its actions dispatch under. Exported the way
/// `history_panel` exports its id, so tests outside the crate name the panel through it
/// instead of spelling `"console"` as a literal.
pub const PANEL_ID: &str = "console";
const CONSOLE_CONTEXT: &str = "Console";
/// The key context `ui`'s `ACTIVATION_CONTEXT` names (a `pub(crate)` const there): the
/// controls that activate on Enter or Space.
const ACTIVATION_CONTEXT: &str = "Button";
/// One list row and the details region are fixed sizes so `uniform_list` keeps one row
/// height and the panel never jumps when an entry expands.
const ROW_HEIGHT_REMS: f32 = 1.75;
const DETAILS_HEIGHT_REMS: f32 = 14.;
/// The text filter's box (board 24:4097): 224 x 24 px.
const FILTER_WIDTH_PX: f32 = 224.;
const FILTER_HEIGHT_PX: f32 = 24.;
/// The size column (board 24:4097) is a fixed 56 px, right-aligned, so sizes line up.
const SIZE_COLUMN_PX: f32 = 56.;
/// Debug selectors the layout tests measure the drawn frame through.
pub(crate) const TEXT_FILTER_SELECTOR: &str = "console-text-filter";
pub(crate) const ENTRIES_AREA_SELECTOR: &str = "console-entries-area";
pub(crate) const EMPTY_STATE_SELECTOR: &str = "console-empty-state";
pub(crate) const ENTRY_ROW_SELECTOR: &str = "console-entry-row";
pub(crate) const DETAILS_SELECTOR: &str = "console-details";
/// Debug selectors the notice tests measure the details sections through: one per
/// section title, so the pane's sections can be told apart from a drawn frame.
pub(crate) const NOTICE_SECTION_SELECTOR: &str = "console-details-notice";
pub(crate) const REQUEST_SECTION_SELECTOR: &str = "console-details-request";
pub(crate) const RESPONSE_SECTION_SELECTOR: &str = "console-details-response";
/// The failed-request details: the message line, the "Request headers"
/// disclosure and its list.
pub(crate) const ERROR_MESSAGE_SELECTOR: &str = "console-error-message";
pub(crate) const REQUEST_HEADERS_TOGGLE: &str = "console-request-headers-toggle";
pub(crate) const REQUEST_HEADERS_SELECTOR: &str = "console-request-headers";
const REQUEST_HEADERS_LABEL: &str = "Request headers";
/// What a header value the redaction masked reads as.
const REDACTED_LABEL: &str = "redacted";
/// Debug selectors the toolbar tests measure the icon buttons through.
const PAUSE_CONTROL: &str = "console-pause-control";
const CLEAR_CONTROL: &str = "console-clear-control";
pub(crate) const EXPORT_HAR_CONTROL: &str = "console-export-har-control";
/// The level filter's segments, in bar order: each segment's id and label, and the level
/// it filters by — `None` is "All", which shows every level (REQ-CON-02).
const LEVEL_FILTERS: [(&str, &str, Option<ConsoleLevel>); 4] = [
    ("console-filter-all", "All", None),
    ("console-filter-info", "Info", Some(ConsoleLevel::Info)),
    (
        "console-filter-warning",
        "Warning",
        Some(ConsoleLevel::Warning),
    ),
    ("console-filter-error", "Error", Some(ConsoleLevel::Error)),
];

/// The Console panel: the entry list, its filters and the expanded raw view.
pub struct ConsolePanel {
    focus_handle: FocusHandle,
    level_filter: Option<ConsoleLevel>,
    protocol_filter: Option<SharedString>,
    text_filter: Entity<TextInput>,
    /// The level filter: one segmented control with one selection (S02/R02).
    level_bar: Entity<TabBar>,
    /// The buffer index of the entry whose raw text the details region shows.
    expanded: Option<usize>,
    /// That entry's store id. A ring-buffer eviction shifts every buffer index, so
    /// [`Self::track_expanded_entry`] keeps the two in step: the expansion follows its own
    /// entry — also while a live session updates it in place — and is dropped
    /// once the entry is gone.
    expanded_id: Option<ConsoleEntryId>,
    /// Whether the expanded error entry's "Request headers" list is open. It
    /// belongs to the expansion: a different entry opens with its headers folded.
    headers_open: bool,
    /// One focus handle per visible row key (the `ui::Button` per-id focus shape): rows
    /// are tab stops, and a handle follows its key, so focus survives pushes that evict
    /// the oldest entry. Kept fresh by [`Self::sync_row_focus`], never by render.
    row_focus: HashMap<String, FocusHandle>,
    /// Whether Clear is waiting for its confirm, and the two buttons focus moves
    /// between while it is up (Cancel on open, Clear on close).
    confirming_clear: bool,
    clear_focus: FocusHandle,
    cancel_clear_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ConsolePanel {
    /// A panel over the store's entries, ready to be registered in the bottom dock.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text_filter = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("Filter console entries")
                .with_text_size(TextSize::Small)
                .without_focus_ring()
        });
        let level_bar = cx.new(|cx| TabBar::new(cx).segmented().with_tabs(level_tabs()));
        let subscriptions = vec![
            cx.observe_global::<ConsoleStore>(|this, cx| this.refresh(cx)),
            cx.subscribe(&text_filter, |this, _input, _: &TextInputEvent, cx| {
                // The rows follow the field's text, so any change re-filters.
                this.refresh(cx);
            }),
            cx.subscribe(&level_bar, Self::on_level_bar_event),
        ];
        let mut panel = Self {
            focus_handle: cx.focus_handle(),
            level_filter: None,
            protocol_filter: None,
            text_filter,
            level_bar,
            expanded: None,
            expanded_id: None,
            headers_open: false,
            row_focus: HashMap::new(),
            confirming_clear: false,
            clear_focus: cx.focus_handle(),
            cancel_clear_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        panel.sync_row_focus(cx);
        panel
    }

    /// Show only entries of `level` — `None` shows every level. What the level segments
    /// call.
    pub fn set_level_filter(&mut self, level: Option<ConsoleLevel>, cx: &mut Context<Self>) {
        self.level_filter = level;
        self.clear_expansion();
        self.sync_level_bar(cx);
        self.refresh(cx);
    }

    /// The level bar's events: clicking a segment, or moving onto one with the arrows,
    /// sets the filter. An event that no longer describes the bar's selection is a stale
    /// echo and is dropped (`response_viewer`'s mode bar does the same).
    fn on_level_bar_event(
        &mut self,
        level_bar: Entity<TabBar>,
        event: &TabBarEvent,
        cx: &mut Context<Self>,
    ) {
        let index = match event {
            TabBarEvent::Selected { index } | TabBarEvent::Activated { index } => *index,
        };
        if index != level_bar.read(cx).selected() {
            return;
        }
        let Some((_, _, level)) = LEVEL_FILTERS.get(index) else {
            return;
        };
        self.set_level_filter(*level, cx);
    }

    /// Keep the bar's selection on the filter, so a filter set from code never leaves
    /// the control showing another segment. While the selection already agrees this is a
    /// no-op, which is also what stops the bar's own echo at one hop.
    fn sync_level_bar(&mut self, cx: &mut Context<Self>) {
        let selected = LEVEL_FILTERS
            .iter()
            .position(|(_, _, level)| *level == self.level_filter)
            .unwrap_or(0);
        self.level_bar.update(cx, |level_bar, cx| {
            if level_bar.selected() != selected {
                level_bar.set_selected(selected, cx);
            }
        });
    }

    /// Show only entries of `protocol` — `None` shows every protocol. What the protocol
    /// chip calls; v1 logs `http` only.
    pub fn set_protocol_filter(&mut self, protocol: Option<SharedString>, cx: &mut Context<Self>) {
        self.protocol_filter = protocol;
        self.clear_expansion();
        self.refresh(cx);
    }

    /// The buffer indices of the entries the list shows right now, oldest first.
    pub fn visible_entries(&self, cx: &App) -> Vec<usize> {
        visible_entries(
            cx.global::<ConsoleStore>().entries(),
            self.level_filter,
            self.protocol_filter.as_deref(),
            &self.text_filter.read(cx).text(),
        )
    }

    /// Every visible row as its entry's buffer index and its stable row key, in row
    /// order: the entry's store id (a row id never encodes a row position). The key
    /// keeps hover and keyboard focus on the same entry across pushes, evictions, filter
    /// changes and a live session's in-place updates.
    fn visible_rows(&self, cx: &App) -> Vec<(usize, String)> {
        let store = cx.global::<ConsoleStore>();
        self.visible_entries(cx)
            .into_iter()
            .map(|entry_index| {
                let key = match store.id_at(entry_index) {
                    Some(id) => format!("console-entry-{id:x}"),
                    None => format!("console-entry-gone-{entry_index}"),
                };
                (entry_index, key)
            })
            .collect()
    }

    /// Keep one focus handle per visible row key (the `ui::Button` per-id focus shape),
    /// dropping handles for rows no longer shown. Never called from render, which must
    /// stay a pure read of state.
    fn sync_row_focus(&mut self, cx: &mut App) {
        let keys: HashSet<String> = self
            .visible_rows(cx)
            .into_iter()
            .map(|(_, key)| key)
            .collect();
        self.row_focus.retain(|key, _| keys.contains(key));
        for key in keys {
            self.row_focus
                .entry(key)
                .or_insert_with(|| cx.focus_handle());
        }
    }

    /// Re-filter and redraw. Every place that changes what the list shows funnels here,
    /// so the rows' focus handles are never stale when a frame draws them.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.track_expanded_entry(cx);
        self.sync_row_focus(cx);
        cx.notify();
    }

    /// Drop the expansion entirely.
    fn clear_expansion(&mut self) {
        self.expanded = None;
        self.expanded_id = None;
        self.headers_open = false;
    }

    /// Keep the expansion on its own entry as the buffer changes: a push over the
    /// cap evicts from the front and shifts every buffer index, so the stored index is
    /// re-pointed at the entry's new place and dropped when the entry itself is gone —
    /// never left showing whatever now sits at the old index.
    fn track_expanded_entry(&mut self, cx: &App) {
        let Some(id) = self.expanded_id else {
            return;
        };
        match cx.global::<ConsoleStore>().index_of(id) {
            Some(entry_index) => self.expanded = Some(entry_index),
            None => self.clear_expansion(),
        }
    }

    fn clear_entries(&mut self, _: &Clear, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_clear(window, cx);
    }

    /// Clear asks first, at the Clear button; an empty console has nothing to ask about.
    fn ask_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.global::<ConsoleStore>().is_empty() {
            return;
        }
        self.confirming_clear = true;
        window.focus(&self.cancel_clear_focus, cx);
        cx.notify();
    }

    fn cancel_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.confirming_clear {
            return;
        }
        self.confirming_clear = false;
        window.focus(&self.clear_focus, cx);
        cx.notify();
    }

    fn confirm_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.confirming_clear {
            return;
        }
        self.confirming_clear = false;
        self.clear_expansion();
        ConsoleStore::clear(cx);
        self.refresh(cx);
        window.focus(&self.clear_focus, cx);
        cx.notify();
    }

    /// Whether Clear is waiting for its confirm.
    pub fn is_confirming_clear(&self) -> bool {
        self.confirming_clear
    }

    fn export_har(&mut self, _: &ExportHar, window: &mut Window, cx: &mut Context<Self>) {
        self.open_har_export(window, cx);
    }

    /// Open the Export HAR dialog over the workspace: the expanded entry is the
    /// "Selected entry" scope. A panel outside a workspace has no modal layer to open it on.
    fn open_har_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Some(workspace)) = window.root::<Workspace>() else {
            return;
        };
        let store = cx.global::<ConsoleStore>();
        let selected = self
            .expanded
            .and_then(|entry_index| store.entries().get(entry_index).cloned());
        let all: Vec<ConsoleEntry> = store.entries().iter().cloned().collect();
        let weak_workspace = workspace.downgrade();
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, |_, cx| {
                HarExportDialog::new(
                    selected,
                    all,
                    api_model::SecretValues::new(),
                    HarExportDialog::default_path(),
                    weak_workspace,
                    cx,
                )
            });
        });
    }

    fn toggle_pause(&mut self, _: &Pause, _window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_paused(cx);
    }

    fn toggle_paused(&mut self, cx: &mut Context<Self>) {
        let paused = cx.global::<ConsoleStore>().is_paused();
        ConsoleStore::set_paused(cx, !paused);
        cx.notify();
    }

    /// Expand or fold the entry `entry_id` names. An entry that left the buffer since it
    /// was drawn clears the expansion rather than expand whatever sits at its old index.
    fn toggle_entry(&mut self, entry_id: Option<ConsoleEntryId>, cx: &mut Context<Self>) {
        match entry_id.and_then(|id| cx.global::<ConsoleStore>().index_of(id)) {
            Some(entry_index) => self.toggle_expanded(entry_index, cx),
            None => {
                self.clear_expansion();
                cx.notify();
            }
        }
    }

    fn toggle_expanded(&mut self, entry_index: usize, cx: &mut Context<Self>) {
        if self.expanded == Some(entry_index) {
            self.clear_expansion();
        } else {
            self.expanded = Some(entry_index);
            self.headers_open = false;
            self.expanded_id = cx.global::<ConsoleStore>().id_at(entry_index);
        }
        cx.notify();
    }

    /// Open or fold the expanded error entry's "Request headers" list.
    pub fn toggle_request_headers(&mut self, cx: &mut Context<Self>) {
        self.headers_open = !self.headers_open;
        cx.notify();
    }

    /// The expanded error entry's details exactly as the pane draws them, in order: the
    /// error message, the "Request headers" disclosure and — while it is open — one
    /// `Name: value` line per header. [`None`] when the expanded entry is not a failed
    /// request. What a test reads the drawn text by.
    pub fn expanded_error_texts(&self, cx: &App) -> Option<Vec<String>> {
        let entry = self
            .expanded
            .and_then(|entry_index| cx.global::<ConsoleStore>().entries().get(entry_index))?;
        let details = ErrorDetails::of(entry)?;
        let mut texts = vec![details.message.clone(), REQUEST_HEADERS_LABEL.to_string()];
        if self.headers_open {
            texts.extend(
                details
                    .headers
                    .iter()
                    .map(|(name, value)| format!("{name}: {value}")),
            );
        }
        Some(texts)
    }

    /// One list row: the summary line (REQ-CON-01) — level, method, status, URL, time
    /// and size — or, for a feed notice (no raw request of its own), its text. The row is
    /// a control (`ui::Button`'s shape): a tab stop per row key that Enter or Space
    /// activates like a click, so the raw details expand without a mouse.
    fn render_row(&self, entry_index: usize, key: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = cx.global::<ConsoleStore>().entries().get(entry_index) else {
            // The ring buffer dropped the entry between filtering and drawing.
            return div().into_any_element();
        };
        let expanded = self.expanded == Some(entry_index);
        let failed = ErrorDetails::of(entry).is_some();
        let focus_handle = self
            .row_focus
            .get(key)
            .map(|handle| handle.clone().tab_stop(true));
        let row = h_flex()
            .id(ElementId::NamedChild(
                Arc::new(ElementId::Name(SharedString::from(key.to_string()))),
                SharedString::new_static("details-toggle"),
            ))
            .key_context(ACTIVATION_CONTEXT)
            .role(Role::Button)
            .aria_label("Expand request and response details")
            .aria_toggled(expanded.into())
            .debug_selector(|| ENTRY_ROW_SELECTOR.to_owned())
            .w_full()
            .h(rems(ROW_HEIGHT_REMS))
            .min_w_0()
            .gap(DynamicSpacing::Base08.rems(cx))
            .px(DynamicSpacing::Base08.rems(cx))
            // The border is always drawn (transparent) so the focus ring shows without
            // moving the row's layout.
            .border_1()
            .border_color(cx.theme().colors().border_transparent)
            .focus_visible(|row| row.border_color(cx.theme().colors().border_focused))
            .cursor_pointer()
            .map(|row| {
                // A failed request reads as one on the row itself (mockup section 9):
                // the error background, with the icon and the words carrying the state
                // too, never the colour alone.
                if failed {
                    row.bg(cx.theme().status().error_background)
                } else {
                    row.when(expanded, |row| row.bg(cx.theme().colors().element_selected))
                        .hover(|row| row.bg(cx.theme().colors().element_hover))
                }
            })
            .map(|row| match focus_handle.as_ref() {
                // The `ui::Button` shape: with a handle the handle's own tab stop decides
                // the tab order, and GPUI turns an Enter or Space press on the focused row
                // into the same click a mouse makes.
                Some(handle) => row.track_focus(handle),
                None => row.focusable().tab_stop(true),
            })
            .on_click({
                // The click names the entry drawn, not its index: an eviction between
                // this frame and the click shifts every index.
                let entry_id = cx.global::<ConsoleStore>().id_at(entry_index);
                cx.listener(move |this, _, _, cx| this.toggle_entry(entry_id, cx))
            })
            .child(
                Icon::new(level_icon(entry.level))
                    .size(IconSize::Small)
                    .color(level_color(entry.level)),
            );
        let method = entry
            .method
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| entry.protocol.clone());
        if let Some(details) = ErrorDetails::of(entry) {
            // A failed request reads red end to end (board 24:4097): the em dash stands
            // in for the status and the size no response carried.
            return row
                .child(disclosure(expanded))
                .child(row_mono(method, Color::Error))
                .child(row_mono(
                    entry
                        .status
                        .map_or_else(|| MISSING_VALUE.to_string(), |status| status.to_string()),
                    Color::Error,
                ))
                .child(url_cell(entry.url.clone(), Color::Error))
                .child(
                    div().min_w_0().child(
                        Label::new(details.message)
                            .size(LabelSize::Small)
                            .color(Color::Error)
                            .truncate(),
                    ),
                )
                .child(row_text(format_time(entry.time), Color::Error))
                .child(size_cell(
                    entry
                        .size
                        .map_or_else(|| MISSING_VALUE.to_string(), ui::format_size),
                    Color::Error,
                ))
                .into_any_element();
        }
        if let Some(notice) = entry.notice() {
            return row
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(notice.to_owned())
                            .size(LabelSize::Small)
                            .color(level_color(entry.level))
                            .truncate(),
                    ),
                )
                .into_any_element();
        }
        let method_color = method_color(&method, cx);
        // The disclosure says the row opens (mockup section 9) — every wire entry has
        // raw text to expand into.
        row.child(disclosure(expanded))
            .child(row_mono(method, method_color))
            .children(
                entry
                    .status
                    .map(|status| row_mono(status.to_string(), status_color(status))),
            )
            .child(url_cell(entry.url.clone(), Color::Default))
            .child(row_text(format_time(entry.time), Color::Muted))
            .child(size_cell(format_size(entry.size), Color::Muted))
            .into_any_element()
    }

    /// The expanded entry (REQ-CON-03, board 24:4764) below the list: the request line,
    /// the "Request headers" disclosure, then the response's status line — or a failed
    /// request's message, or a notice's message under its own `Notice` section, never
    /// under a response's.
    fn render_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.expanded.and_then(|entry_index| {
            cx.global::<ConsoleStore>()
                .entries()
                .get(entry_index)
                .cloned()
        }) else {
            return div().into_any_element();
        };
        let pane = v_flex()
            .id(SharedString::new_static("console-details"))
            .debug_selector(|| DETAILS_SELECTOR.to_owned())
            // Shares the dock with the list (both grow, neither starves): in a short dock
            // the expanded row itself stays on screen above its details.
            .flex_1()
            .min_h_0()
            .max_h(rems(DETAILS_HEIGHT_REMS))
            .overflow_y_scroll()
            .gap(DynamicSpacing::Base06.rems(cx))
            .p(DynamicSpacing::Base08.rems(cx))
            .border_1()
            .border_color(cx.theme().colors().border);
        if let Some(details) = ErrorDetails::of(&entry) {
            return pane
                .child(
                    div()
                        .debug_selector(|| ERROR_MESSAGE_SELECTOR.to_owned())
                        .child(Label::new(details.message).color(Color::Error)),
                )
                .child(self.render_request_headers(details.headers, cx))
                .into_any_element();
        }
        if let Some(notice) = entry.notice() {
            // A notice is a message the entry carries, not wire text: it gets its own
            // section and is never drawn as a response the wire never sent.
            return pane
                .children((!entry.raw_request.is_empty()).then(|| {
                    raw_section("Request", REQUEST_SECTION_SELECTOR, &entry.raw_request, cx)
                }))
                .child(raw_section("Notice", NOTICE_SECTION_SELECTOR, notice, cx))
                .into_any_element();
        }
        let status_line = response_status_line(&entry);
        let status_color = entry.status.map_or(Color::Muted, status_color);
        let headers = request_headers(&entry.raw_request);
        pane.when(!entry.raw_request.is_empty(), |pane| {
            pane.child(
                v_flex()
                    .debug_selector(|| REQUEST_SECTION_SELECTOR.to_owned())
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .child(section_title("Request"))
                    .child(row_mono(request_line(&entry), Color::Default)),
            )
            .child(self.render_request_headers(headers, cx))
        })
        .when(!entry.raw_response.is_empty(), |pane| {
            pane.child(
                v_flex()
                    .debug_selector(|| RESPONSE_SECTION_SELECTOR.to_owned())
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .child(section_title("Response"))
                    .child(row_mono(status_line, status_color)),
            )
        })
        .into_any_element()
    }

    /// The "Request headers" disclosure and — while it is open — the headers the request
    /// carried, each value as the feed's redaction left it (a masked one reads
    /// "redacted": a word, not a row of dots a screen reader spells out).
    fn render_request_headers(
        &self,
        headers: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let headers_open = self.headers_open;
        v_flex()
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(
                div()
                    .debug_selector(|| REQUEST_HEADERS_TOGGLE.to_owned())
                    .child(
                        Button::new(REQUEST_HEADERS_TOGGLE, REQUEST_HEADERS_LABEL)
                            .style(ButtonStyle::Transparent)
                            .size(ButtonSize::None)
                            .label_color(Color::Muted)
                            .aria_expanded(headers_open)
                            .start_icon(
                                Icon::new(chevron(headers_open))
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_request_headers(cx)),
                            ),
                    ),
            )
            .when(headers_open, |pane| {
                pane.child(
                    v_flex()
                        .debug_selector(|| REQUEST_HEADERS_SELECTOR.to_owned())
                        .pl(DynamicSpacing::Base16.rems(cx))
                        .gap(DynamicSpacing::Base06.rems(cx))
                        .children(headers.into_iter().map(|(name, value)| {
                            let value_color = if value == REDACTED_LABEL {
                                Color::Disabled
                            } else {
                                Color::Default
                            };
                            h_flex()
                                .min_w_0()
                                .gap(DynamicSpacing::Base08.rems(cx))
                                .child(row_mono(format!("{name}:"), Color::Muted))
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(row_mono(value, value_color).truncate()),
                                )
                        })),
                )
            })
            .into_any_element()
    }

    /// The filter row: the level segments of one segmented control, the protocol chip,
    /// the text filter, and pause and clear on the right, with the Paused state called
    /// out while it is on.
    fn render_toolbar(
        &self,
        paused: bool,
        filter_focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .w_full()
            .gap(DynamicSpacing::Base12.rems(cx))
            .px(DynamicSpacing::Base08.rems(cx))
            .py(DynamicSpacing::Base04.rems(cx))
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .child(self.level_bar.clone())
            .child(
                Button::new("console-filter-protocol", "HTTP")
                    .style(chip_style(self.protocol_filter.is_some()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let filter = if this.protocol_filter.is_some() {
                            None
                        } else {
                            Some(SharedString::new_static("http"))
                        };
                        this.set_protocol_filter(filter, cx);
                    })),
            )
            .child(
                h_flex()
                    .debug_selector(|| TEXT_FILTER_SELECTOR.to_owned())
                    .flex_none()
                    .w(px_to_rems(FILTER_WIDTH_PX))
                    .h(px_to_rems(FILTER_HEIGHT_PX))
                    .items_center()
                    .gap(DynamicSpacing::Base02.rems(cx))
                    .px(DynamicSpacing::Base08.rems(cx))
                    .border_1()
                    .border_color(if filter_focused {
                        cx.theme().colors().border_focused
                    } else {
                        cx.theme().colors().border
                    })
                    .rounded_sm()
                    .child(
                        Icon::new(IconName::Filter)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(div().flex_1().min_w_0().child(self.text_filter.clone())),
            )
            .child(div().flex_1())
            .children(paused.then(|| Badge::new("Paused").severity(Severity::Warning)))
            .child(
                div().debug_selector(|| PAUSE_CONTROL.to_owned()).child(
                    IconButton::new(
                        "console-pause",
                        if paused {
                            IconName::Play
                        } else {
                            IconName::Pause
                        },
                        Tooltip::text(if paused {
                            "Resume console"
                        } else {
                            "Pause console"
                        }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_paused(cx))),
                ),
            )
            .child(
                div()
                    .debug_selector(|| EXPORT_HAR_CONTROL.to_owned())
                    .child(
                        IconButton::new(
                            "console-export-har",
                            IconName::Download,
                            Tooltip::for_action("Export HAR", &ExportHar),
                        )
                        .size(ButtonSize::Compact)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_har_export(window, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .debug_selector(|| CLEAR_CONTROL.to_owned())
                    .child(
                        IconButton::new(
                            "console-clear",
                            IconName::Trash,
                            Tooltip::text("Clear console"),
                        )
                        .focus_handle(self.clear_focus.clone())
                        .on_click(cx.listener(|this, _, window, cx| this.ask_clear(window, cx))),
                    )
                    .children(self.confirming_clear.then(|| {
                        let count = cx.global::<ConsoleStore>().len();
                        let noun = if count == 1 { "entry" } else { "entries" };
                        let confirm_weak = cx.weak_entity();
                        let cancel_weak = cx.weak_entity();
                        ConfirmPopover::new(
                            "console-clear-confirm",
                            format!("Clear all {count} console {noun}? This cannot be undone."),
                            "Clear",
                            self.cancel_clear_focus.clone(),
                            move |window, cx| {
                                if confirm_weak
                                    .update(cx, |this, cx| this.confirm_clear(window, cx))
                                    .is_err()
                                {
                                    // Handled: the panel went away with its window.
                                }
                            },
                            move |window, cx| {
                                if cancel_weak
                                    .update(cx, |this, cx| this.cancel_clear(window, cx))
                                    .is_err()
                                {
                                    // Handled: the panel went away with its window.
                                }
                            },
                        )
                        .anchor(cx)
                    })),
            )
            .into_any_element()
    }
}

impl Render for ConsolePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let paused = cx.global::<ConsoleStore>().is_paused();
        let filter_focused = self
            .text_filter
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        // `VirtualList`'s row-key and row closures run without `self` and without the
        // store, so the (entry index, row key) pairs of the visible rows are snapshotted
        // here (the shape `command_palette`'s picker uses).
        let rows: Rc<[(usize, String)]> = self.visible_rows(cx).into();
        let rows_for_keys = Rc::clone(&rows);
        let rows_for_render = Rc::clone(&rows);
        let list = VirtualList::new(
            ElementId::from(&self.focus_handle),
            rows.len(),
            move |row| match rows_for_keys.get(row) {
                Some((_, key)) => ElementId::Name(SharedString::from(key.clone())),
                None => ElementId::Name(SharedString::new_static("console-entry-gone")),
            },
            cx.processor(
                move |this, row: usize, _window, cx| match rows_for_render.get(row) {
                    Some((entry_index, key)) => this.render_row(*entry_index, key, cx),
                    None => div().into_any_element(),
                },
            ),
        );
        v_flex()
            .id(PANEL_ID)
            .track_focus(&self.focus_handle)
            .key_context(CONSOLE_CONTEXT)
            .on_action(cx.listener(Self::clear_entries))
            .on_action(cx.listener(Self::toggle_pause))
            .on_action(cx.listener(Self::export_har))
            .size_full()
            .font_ui(cx)
            // Labels without a colour and the raw request/response text inherit this;
            // without it they fell back to GPUI's black, unreadable in the dark theme.
            .text_color(cx.theme().colors().text)
            .child(self.render_toolbar(paused, filter_focused, cx))
            .child(
                v_flex()
                    .debug_selector(|| ENTRIES_AREA_SELECTOR.to_owned())
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .map(|container| {
                        if rows.is_empty() {
                            container.child(
                                v_flex().flex_1().items_center().justify_center().child(
                                    div()
                                        .debug_selector(|| EMPTY_STATE_SELECTOR.to_owned())
                                        .child(
                                            Label::new("No console entries")
                                                .size(LabelSize::Small)
                                                .color(Color::Muted),
                                        ),
                                ),
                            )
                        } else {
                            container.child(list)
                        }
                    }),
            )
            .child(self.render_details(cx))
    }
}

impl Focusable for ConsolePanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Panel for ConsolePanel {
    fn panel_id(&self) -> &'static str {
        PANEL_ID
    }

    fn title(&self, _cx: &App) -> SharedString {
        SharedString::new_static("Console")
    }

    fn icon(&self) -> IconName {
        IconName::Terminal
    }

    fn position(&self, _cx: &App) -> DockPosition {
        DockPosition::Bottom
    }
}

/// The buffer indices of the entries matching every filter, oldest first: the level and
/// protocol match exactly (case-insensitively for the protocol), and the text is a
/// case-insensitive match on the URL, the method and the raw request and response text.
fn visible_entries(
    entries: &VecDeque<ConsoleEntry>,
    level: Option<ConsoleLevel>,
    protocol: Option<&str>,
    text: &str,
) -> Vec<usize> {
    let query = text.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            level.is_none_or(|level| entry.level == level)
                && protocol.is_none_or(|protocol| entry.protocol.eq_ignore_ascii_case(protocol))
                && (query.is_empty() || entry_matches_text(entry, &query))
        })
        .map(|(index, _)| index)
        .collect()
}

/// Whether `query` (already lowercased) appears in the entry's URL, method or raw text.
fn entry_matches_text(entry: &ConsoleEntry, query: &str) -> bool {
    entry.url.to_lowercase().contains(query)
        || entry
            .method
            .as_ref()
            .is_some_and(|method| method.to_string().to_lowercase().contains(query))
        || entry.raw_request.to_lowercase().contains(query)
        || entry.raw_response.to_lowercase().contains(query)
}

/// A failed request's details, read off its entry: the error message and the
/// headers the feed recorded with the request ([`crate::record_error`]). An entry is one
/// when it is an error carrying a request — a notice (no request of its own) keeps its
/// own shape.
struct ErrorDetails {
    message: String,
    /// `(name, value)` in the order the request carried them; a value the redaction
    /// masked is [`REDACTED_LABEL`].
    headers: Vec<(String, String)>,
}

impl ErrorDetails {
    fn of(entry: &ConsoleEntry) -> Option<Self> {
        if entry.level != ConsoleLevel::Error
            || entry.method.is_none()
            || entry.raw_request.is_empty()
        {
            return None;
        }
        let headers = request_headers(&entry.raw_request);
        Some(Self {
            message: entry.raw_response.clone(),
            headers,
        })
    }
}

/// What a row shows for a value the exchange never produced (no status, no size).
const MISSING_VALUE: &str = "\u{2014}";

/// A row's disclosure chevron (12 px, muted — board 24:4097).
fn disclosure(open: bool) -> Icon {
    Icon::new(chevron(open))
        .size(IconSize::XSmall)
        .color(Color::Muted)
}

/// A row's method or status: small, in the content font.
fn row_mono(text: String, color: Color) -> Label {
    Label::new(text)
        .size(LabelSize::Small)
        .content_font()
        .color(color)
}

/// A row's time or failure text: small, in the UI font.
fn row_text(text: String, color: Color) -> Label {
    Label::new(text).size(LabelSize::Small).color(color)
}

/// The URL column: takes the free width and truncates.
fn url_cell(url: String, color: Color) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(row_mono(url, color).truncate())
}

/// The fixed-width, right-aligned size column.
fn size_cell(size: String, color: Color) -> Div {
    h_flex()
        .flex_none()
        .w(px_to_rems(SIZE_COLUMN_PX))
        .justify_end()
        .child(row_text(size, color))
}

/// The headers a raw request carried, `(name, value)` in wire order; a value the
/// redaction masked reads [`REDACTED_LABEL`].
fn request_headers(raw_request: &str) -> Vec<(String, String)> {
    raw_request
        .lines()
        // The first line is the request line; the headers follow it.
        .skip(1)
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| {
            let value = if value == MASK {
                REDACTED_LABEL.to_string()
            } else {
                value.to_string()
            };
            (name.to_string(), value)
        })
        .collect()
}

/// The request as the details pane names it (board 24:4764): the method and the full
/// URL, `POST https://…` — the wire's request line carries only the path.
fn request_line(entry: &ConsoleEntry) -> String {
    match &entry.method {
        Some(method) => format!("{method} {}", entry.url),
        None => entry.url.clone(),
    }
}

/// The response summary (board 24:4764): `201 Created · 211 ms · 312 B` — the status
/// line's code and reason, then whatever time and size the entry measured.
fn response_status_line(entry: &ConsoleEntry) -> String {
    let status = entry
        .raw_response
        .lines()
        .next()
        .and_then(|line| {
            line.split_once(' ')
                .map(|(_, rest)| rest.trim().to_string())
        })
        .filter(|status| !status.is_empty())
        .or_else(|| entry.status.map(|status| status.to_string()))
        .unwrap_or_default();
    [status, format_time(entry.time), format_size(entry.size)]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// A details section title: small, medium weight.
fn section_title(title: &'static str) -> Label {
    Label::new(title)
        .size(LabelSize::Small)
        .weight(gpui::FontWeight::MEDIUM)
        .color(Color::Default)
}

/// The disclosure chevron: down while open, right while folded.
fn chevron(open: bool) -> IconName {
    if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    }
}

/// The raw request or response block of the expanded entry, or a notice's message under
/// its own section title.
fn raw_section(title: &'static str, selector: &'static str, raw: &str, cx: &App) -> AnyElement {
    v_flex()
        .gap(DynamicSpacing::Base02.rems(cx))
        .debug_selector(|| selector.to_owned())
        .child(Label::new(title).size(LabelSize::Small).color(Color::Muted))
        .child(
            div()
                .font_buffer(cx)
                .text_ui_sm(cx)
                .child(SharedString::from(raw.to_string())),
        )
        .into_any_element()
}

fn chip_style(active: bool) -> ButtonStyle {
    if active {
        ButtonStyle::Tinted(TintColor::Accent)
    } else {
        ButtonStyle::Subtle
    }
}

/// The level filter's segments as the bar draws them.
fn level_tabs() -> Vec<Tab> {
    LEVEL_FILTERS
        .into_iter()
        .map(|(id, label, _level)| Tab::new(id, label))
        .collect()
}

fn level_icon(level: ConsoleLevel) -> IconName {
    match level {
        ConsoleLevel::Info => IconName::Info,
        ConsoleLevel::Warning => IconName::TriangleAlert,
        ConsoleLevel::Error => IconName::CircleX,
    }
}

fn level_color(level: ConsoleLevel) -> Color {
    match level {
        ConsoleLevel::Info => Color::Info,
        ConsoleLevel::Warning => Color::Warning,
        ConsoleLevel::Error => Color::Error,
    }
}

fn status_color(status: u16) -> Color {
    match status {
        200..=299 => Color::Success,
        300..=399 => Color::Warning,
        // Board 24:4097: a client error (409) reads as a warning, a server error as an error.
        400..=499 => Color::Warning,
        500..=599 => Color::Error,
        _ => Color::Muted,
    }
}

/// The exchange time as the summary line shows it: blank when the entry carries none, in
/// the shared `ui` form every pane shows a duration in.
fn format_time(time: Option<Duration>) -> String {
    time.map_or_else(String::new, ui::format_duration)
}

/// The response size as the summary line shows it: blank when the entry carries none, in
/// the shared `ui` form every pane shows a size in ([`format_time`]'s size twin).
fn format_size(size: Option<u64>) -> String {
    size.map_or_else(String::new, ui::format_size)
}

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "panel_format_tests.rs"]
mod format_tests;

#[cfg(test)]
#[path = "panel_layout_tests.rs"]
mod layout_tests;

#[cfg(test)]
#[path = "panel_row_height_tests.rs"]
mod row_height_tests;

#[cfg(test)]
#[path = "panel_expanded_tests.rs"]
mod expanded_tests;

#[cfg(test)]
#[path = "panel_notice_tests.rs"]
mod notice_tests;

#[cfg(test)]
#[path = "panel_toolbar_tests.rs"]
mod toolbar_tests;

#[cfg(test)]
#[path = "panel_error_row_tests.rs"]
mod error_row_tests;

#[cfg(test)]
#[path = "panel_board_tests.rs"]
mod board_tests;

#[cfg(test)]
#[path = "panel_clear_confirm_tests.rs"]
mod clear_confirm_tests;

#[cfg(test)]
#[path = "panel_export_har_tests.rs"]
mod export_har_tests;

#[cfg(test)]
#[path = "panel_stale_click_tests.rs"]
mod stale_click_tests;
