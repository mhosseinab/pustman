//! The Message log (REQ-LOG-01/02, REQ-WS-04): one streaming session's events as a
//! virtualized list. Every row shows the direction (↑ sent, ↓ received, • system), the
//! time — absolute or relative to the session's first message, behind a toggle — the
//! type, the size and a one-line preview. Enter or a click expands a row into its full
//! payload (pretty JSON, text, or hexdump rows for binary) and its protocol fields.
//!
//! The log reads a [`SessionStore`] and never copies it: the rows are the store's
//! [`SessionStore::filtered`] events, so the filter decides what is listed. The store's
//! payloads are already redacted, and nothing here logs a payload.
//!
//! `Decision:` an expanded row's detail is lines of the same [`VirtualList`] as the row
//! summaries (the `timeline` redirect-list shape), so every line stays one row tall and a
//! hexdump of a megabyte stays virtualized. A line's element id comes from its event's
//! sequence number — the event's place in the session, which never changes while the
//! session lives, also when the store drops older events past its memory budget — and
//! the line's place in that event's detail, never from the row index. A cleared store
//! starts its numbering again, so the log forgets every expansion then; a drop forgets
//! only the dropped events' expansions and selection.
//!
//! `Decision:` once the store has dropped older events, a banner above the rows
//! says how many ([`dropped_notice`]), so a missing start of the session is never a
//! silent gap. The log also deletes the dropped events' spill files on a background
//! task whenever the store changes, as Clear does.
//!
//! `Decision:` a drop never moves the rows being read: the list's scroll offset is in
//! pixels, so the lines the last frame drew for dropped events (rows and expansion
//! details) come off it (`keep_scroll_position`). The banner sits above the list, not
//! in it, so its first appearance moves the whole list down once without changing
//! which row is at its top.
//!
//! `Decision:` the detail is computed when the row is expanded, on a background task
//! (pretty JSON, text lines, hex rows), and cached until it collapses; render only lays
//! the cached lines out. A spilled payload shows its in-memory prefix (as text — a cut
//! JSON document cannot be pretty-printed — or hex) with a note of how much it is, plus
//! "Open full payload": that reads the spill file off the foreground and formats the
//! whole payload; a failed read is shown on that line with the action to retry.
//!
//! `Decision:` memory has caps. "Open full payload" loads at most
//! [`FULL_PAYLOAD_CAP`] (64 MB) into one buffer; a bigger payload says it is too large
//! to open in the log and points at the export, with no button. JSON over
//! [`PRETTY_CAP`] (8 MB) is shown as text, not pretty-printed. Every detail line is cut
//! at [`LINE_CHARS`] (4,000) characters with a note of how many were left out, when the
//! detail is built, so no huge line is shaped on the foreground each frame.
//!
//! `Decision:` the keyboard path is the list itself, one tab stop: Up/Down (and Home/End)
//! move the selected row, Enter or Space expands or collapses it (`timeline`'s
//! `handle_key_down` precedent — the keymaps have no Message log context yet). A click
//! selects, focuses and toggles the row.
//!
//! `Decision:` relative time counts from the session's first message: lifecycle events
//! carry no timestamp of their own (`api_model::SessionEvent`), so they show none.
//! Absolute time is the UTC time of day, the History panel's clock.
//!
//! `Decision:` the log follows every new row to the bottom unless the toolbar's Pause
//! holds it (REQ-LOG-03, [`crate::log_toolbar`]). The toolbar sits in the header, after
//! the time toggle; this file only mounts it and registers its actions.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use api_model::{CloseReason, Message, Payload, ProtocolFields, SessionEvent, SessionMessageKind};
use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, FocusHandle, Focusable, KeyDownEvent,
    Pixels, Role, ScrollStrategy, Subscription, Task, UniformListScrollHandle, WeakEntity, Window,
    point,
};
use time::OffsetDateTime;
use ui::format::{format_duration, format_size};
use ui::prelude::*;

use crate::child_id;
use crate::hex_view::HexRows;
use crate::json_syntax::{JsonToken, json_line_spans};
use crate::log_toolbar::ToolbarState;
use crate::pretty::Formatter;
use crate::session_store::SessionStore;

/// What the log says above its rows once the store dropped `dropped` older events past
/// its memory budget; `None` while it dropped none.
pub fn dropped_notice(dropped: usize) -> Option<String> {
    match dropped {
        0 => None,
        1 => Some("1 older message was dropped to keep the log's memory bounded.".to_owned()),
        dropped => Some(format!(
            "{dropped} older messages were dropped to keep the log's memory bounded."
        )),
    }
}

/// Every line of the log is this tall: the design reference's `compact-row`.
const ROW_HEIGHT_PX: f32 = 32.;
/// The widest the fixed columns get, so the preview starts at the same place on every row.
const TIME_COLUMN_PX: f32 = 96.;
const KIND_COLUMN_PX: f32 = 72.;
/// The compact row's type column and its chip (Figma 106:2510).
const COMPACT_KIND_COLUMN_PX: f32 = 52.;
const KIND_CHIP_WIDTH_PX: f32 = 40.;
const KIND_CHIP_HEIGHT_PX: f32 = 18.;
/// The compact log's size column (Figma: 40 px, right-aligned) and direction bar.
const COMPACT_SIZE_COLUMN_PX: f32 = 40.;
const ACCENT_BAR_PX: f32 = 3.;
/// How far the compact log's expanded payload is indented: under the preview column.
const COMPACT_PAYLOAD_INDENT_PX: f32 = 60.;
const SIZE_COLUMN_PX: f32 = 72.;
const FIELD_LABEL_PX: f32 = 120.;
/// The most characters a one-line preview takes from a payload.
const PREVIEW_CHARS: usize = 200;
/// The most characters a tooltip shows: a one-megabyte line belongs in the row, not in
/// a balloon.
const TOOLTIP_CHARS: usize = 2000;
/// The bytes a binary preview shows as hex.
const BINARY_PREVIEW_BYTES: usize = 16;

/// The label of the action that loads a spilled payload whole.
const OPEN_FULL_PAYLOAD: &str = "Open full payload";

/// The largest spilled payload "Open full payload" loads into memory. Its lines and
/// their strings take a few times its size, so a bigger one is left to the export.
pub(crate) const FULL_PAYLOAD_CAP: u64 = 64 * 1024 * 1024;
/// The largest payload that is pretty-printed: the formatted copy and its lines are
/// several times the payload, so a bigger JSON document is shown as the text it is.
const PRETTY_CAP: usize = 8 * 1024 * 1024;
/// The most characters one detail line keeps; the rest is named, not shaped every frame.
const LINE_CHARS: usize = 4_000;
/// The largest text payload checked for being JSON ([`looks_like_json`]).
const JSON_DETECT_CAP: usize = 64 * 1024;

/// How the time column reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeMode {
    /// The UTC time of day, to the millisecond.
    Absolute,
    /// The time since the session's first message.
    Relative,
}

/// What one summary row shows. Built for the rows on screen only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSummary {
    /// `↑`, `↓` or `•`.
    pub glyph: SharedString,
    /// The glyph's accessible name: "Sent", "Received" or "System".
    pub direction: SharedString,
    pub time: SharedString,
    pub kind: SharedString,
    pub size: SharedString,
    /// One line, at most [`PREVIEW_CHARS`] characters.
    pub preview: SharedString,
}

/// A summary row or a line of an expanded row's detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineRef {
    Summary { seq: usize },
    Detail { seq: usize, line: usize },
}

/// One expanded event in the list: where its summary line is and how many detail lines
/// follow it.
#[derive(Clone, Copy)]
struct Segment {
    seq: usize,
    summary_line: usize,
    len: usize,
}

/// The listed events' sequence numbers, as the list's `'static` closures hold them.
enum Rows {
    /// No filter is hiding anything: row `n` is the `n`th held event, sequence number
    /// `first + n`, so nothing is copied.
    Identity { first: usize, len: usize },
    /// A filter is on: one copy of the store's matching rows per frame. The row-key
    /// closure cannot borrow the store, and a copy kept per push would be quadratic.
    Filtered(Arc<[usize]>),
}

impl Rows {
    fn new(filtered: &[usize], first: usize, event_count: usize) -> Self {
        // The filtered rows are strictly increasing held sequence numbers, so as many
        // rows as held events means every held event, in order.
        if filtered.len() == event_count {
            Self::Identity {
                first,
                len: event_count,
            }
        } else {
            Self::Filtered(Arc::from(filtered))
        }
    }

    fn get(&self, position: usize) -> Option<usize> {
        match self {
            Self::Identity { first, len } => (position < *len).then_some(first + position),
            Self::Filtered(rows) => rows.get(position).copied(),
        }
    }
}

/// Where each expanded, listed event's summary line is and how many detail lines follow
/// it. Built from the expanded events only (a handful), never from every row.
fn segments(rows: &[usize], expanded: &BTreeMap<usize, Detail>) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut shift = 0;
    for (&seq, detail) in expanded {
        let Ok(position) = rows.binary_search(&seq) else {
            continue;
        };
        let len = detail.line_count();
        segments.push(Segment {
            seq,
            summary_line: position + shift,
            len,
        });
        shift += len;
    }
    segments
}

/// How many list lines the rows and their expansions take.
fn line_count(row_count: usize, segments: &[Segment]) -> usize {
    row_count + segments.iter().map(|segment| segment.len).sum::<usize>()
}

/// The list line of the event's summary row, when the event is listed.
fn summary_line(rows: &[usize], segments: &[Segment], seq: usize) -> Option<usize> {
    let position = rows.binary_search(&seq).ok()?;
    let shift: usize = segments
        .iter()
        .take_while(|segment| segment.seq < seq)
        .map(|segment| segment.len)
        .sum();
    Some(position + shift)
}

/// Which list line is which, for one frame.
struct Layout {
    rows: Rows,
    segments: Vec<Segment>,
}

impl Layout {
    fn line(&self, index: usize) -> Option<LineRef> {
        let mut shift = 0;
        for segment in &self.segments {
            if index <= segment.summary_line {
                break;
            }
            if index <= segment.summary_line + segment.len {
                return Some(LineRef::Detail {
                    seq: segment.seq,
                    line: index - segment.summary_line - 1,
                });
            }
            shift += segment.len;
        }
        let seq = self.rows.get(index.checked_sub(shift)?)?;
        Some(LineRef::Summary { seq })
    }

    /// How many lines the layout has in all.
    fn line_count(&self) -> usize {
        let rows = match &self.rows {
            Rows::Identity { len, .. } => *len,
            Rows::Filtered(rows) => rows.len(),
        };
        line_count(rows, &self.segments)
    }

    /// How many of the layout's lines belong to events numbered `from..to`, which all sit
    /// at the top of the list when they are the oldest events: summary rows and the
    /// detail lines of their expansions.
    fn lines_of(&self, from: usize, to: usize) -> usize {
        let before = |seq: usize| match &self.rows {
            Rows::Identity { first, len } => seq.saturating_sub(*first).min(*len),
            Rows::Filtered(rows) => rows.partition_point(|&row| row < seq),
        };
        let details: usize = self
            .segments
            .iter()
            .filter(|segment| (from..to).contains(&segment.seq))
            .map(|segment| segment.len)
            .sum();
        before(to).saturating_sub(before(from)) + details
    }
}

/// The payload part of an expanded row.
enum DetailBody {
    /// Nothing to show: a lifecycle event.
    None,
    /// Being formatted on a background task.
    Formatting,
    Lines(Arc<Vec<SharedString>>),
    Hex(Arc<HexRows>),
}

/// A spilled payload the user has not opened whole yet.
struct SpillSource {
    path: PathBuf,
    prefix: Arc<Vec<u8>>,
    /// The whole payload's size, at most [`FULL_PAYLOAD_CAP`].
    len: u64,
    kind: SessionMessageKind,
    loading: bool,
    error: Option<SharedString>,
}

/// One expanded event's detail, cached from expansion until it collapses.
struct Detail {
    fields: Vec<(SharedString, SharedString)>,
    note: Option<SharedString>,
    body: DetailBody,
    spill: Option<SpillSource>,
    /// The formatting or the full-payload read; dropping it with the detail cancels it.
    _task: Option<Task<()>>,
}

impl Detail {
    fn line_count(&self) -> usize {
        let body = match &self.body {
            DetailBody::None => 0,
            DetailBody::Formatting => 1,
            DetailBody::Lines(lines) => lines.len(),
            DetailBody::Hex(rows) => rows.row_count(),
        };
        self.fields.len()
            + usize::from(self.note.is_some())
            + body
            + usize::from(self.spill.is_some())
    }

    fn line(&self, line: usize) -> Option<DetailLine<'_>> {
        if let Some((label, value)) = self.fields.get(line) {
            return Some(DetailLine::Field { label, value });
        }
        let mut line = line - self.fields.len();
        if let Some(note) = &self.note {
            if line == 0 {
                return Some(DetailLine::Note(note));
            }
            line -= 1;
        }
        let body_len = match &self.body {
            DetailBody::None => 0,
            DetailBody::Formatting => {
                if line == 0 {
                    return Some(DetailLine::Formatting);
                }
                1
            }
            DetailBody::Lines(lines) => match lines.get(line) {
                Some(text) => return Some(DetailLine::Text(text)),
                None => lines.len(),
            },
            DetailBody::Hex(rows) => match rows.row(line) {
                Some(row) => {
                    return Some(DetailLine::Hex(
                        format!("{}  {}  {}", row.offset, row.hex, row.ascii).into(),
                    ));
                }
                None => rows.row_count(),
            },
        };
        match &self.spill {
            Some(spill) if line == body_len => Some(DetailLine::OpenFull {
                loading: spill.loading,
                error: spill.error.as_ref(),
            }),
            _ => None,
        }
    }
}

/// One line of an expanded row's detail.
enum DetailLine<'a> {
    Field {
        label: &'a SharedString,
        value: &'a SharedString,
    },
    Note(&'a SharedString),
    Formatting,
    Text(&'a SharedString),
    Hex(SharedString),
    OpenFull {
        loading: bool,
        error: Option<&'a SharedString>,
    },
}

impl DetailLine<'_> {
    /// The line as text, the way it reads on screen.
    fn text(&self) -> String {
        match self {
            Self::Field { label, value } => format!("{label}: {value}"),
            Self::Note(note) => note.to_string(),
            Self::Formatting => "Formatting…".to_owned(),
            Self::Text(text) => text.to_string(),
            Self::Hex(row) => row.to_string(),
            Self::OpenFull { loading: true, .. } => "Opening full payload…".to_owned(),
            Self::OpenFull {
                error: Some(error), ..
            } => error.to_string(),
            Self::OpenFull { .. } => OPEN_FULL_PAYLOAD.to_owned(),
        }
    }
}

/// The Message log: a [`SessionStore`] as a virtualized, expandable list.
pub struct SessionLog {
    pub(crate) store: Entity<SessionStore>,
    pub(crate) base: ElementId,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    time_mode: TimeMode,
    expanded: BTreeMap<usize, Detail>,
    pub(crate) selected: Option<usize>,
    /// The search field, filters, pause and pending export/copy ([`crate::log_toolbar`]).
    pub(crate) toolbar: ToolbarState,
    /// When the session's first message happened, the zero of relative time.
    origin: Option<u64>,
    /// The sequence number up to which the store's events were searched for
    /// [`Self::origin`].
    origin_scanned: usize,
    /// The store as the last change left it: its clear count, next sequence number and
    /// last matching row.
    seen_generation: u64,
    seen_end: usize,
    seen_last_row: Option<usize>,
    /// The layout of the last frame, which the list's pixel scroll offset belongs to.
    drawn_layout: Option<Rc<Layout>>,
    /// The first sequence number whose lines are still counted in the scroll offset:
    /// the drops before it were already taken out of the offset.
    scroll_kept_from: usize,
    /// When this log saw each held system event (connect, close, error) arrive, in Unix
    /// milliseconds: those events carry no time of their own, and every row shows one.
    event_times: BTreeMap<usize, u64>,
    /// The text messages whose payload is a JSON document ([`looks_like_json`]), found
    /// once when they arrive so drawing a row never parses its payload.
    json_rows: BTreeSet<usize>,
    _subscriptions: Vec<Subscription>,
}

impl SessionLog {
    pub fn new(store: Entity<SessionStore>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&store, |log, store, cx| log.on_store_changed(store, cx));
        let mut log = Self {
            base: ElementId::from(("session-log", cx.entity_id())),
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            time_mode: TimeMode::Absolute,
            expanded: BTreeMap::new(),
            selected: None,
            toolbar: ToolbarState::new(cx),
            origin: None,
            origin_scanned: 0,
            seen_generation: 0,
            seen_end: 0,
            seen_last_row: None,
            drawn_layout: None,
            scroll_kept_from: 0,
            event_times: BTreeMap::new(),
            json_rows: BTreeSet::new(),
            _subscriptions: vec![subscription],
            store: store.clone(),
        };
        let (generation, dropped, end, last_row) = {
            let store = store.read(cx);
            (
                store.generation(),
                store.dropped(),
                store.end_seq(),
                store.filtered().last().copied(),
            )
        };
        log.delete_dropped_spill_files(&store, cx);
        log.scan_origin(cx);
        log.record_event_times(dropped, end, cx);
        log.seen_generation = generation;
        log.seen_end = end;
        log.seen_last_row = last_row;
        log.scroll_kept_from = dropped;
        log
    }

    /// [`Self::new`] with the toolbar's search field, which needs a window. Hosts build
    /// the log with this; `new` is the windowless log without a search field.
    pub fn new_in(
        store: Entity<SessionStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut log = Self::new(store, cx);
        log.mount_search(window, cx);
        log
    }

    /// The store the log shows.
    pub fn store(&self) -> &Entity<SessionStore> {
        &self.store
    }

    pub fn time_mode(&self) -> TimeMode {
        self.time_mode
    }

    pub fn set_time_mode(&mut self, mode: TimeMode, cx: &mut Context<Self>) {
        self.time_mode = mode;
        cx.notify();
    }

    /// The element id (and test selector) of the summary row of the event numbered `seq`.
    pub fn row_element_id(&self, seq: usize) -> ElementId {
        child_id(&self.base, format!("event-{seq}"))
    }

    /// The element id of line `line` of the event's expanded detail.
    pub fn detail_line_element_id(&self, seq: usize, line: usize) -> ElementId {
        child_id(&self.base, format!("event-{seq}-line-{line}"))
    }

    pub fn is_expanded(&self, seq: usize) -> bool {
        self.expanded.contains_key(&seq)
    }

    /// The summary of the event numbered `seq`, as its row shows it.
    pub fn summary(&self, seq: usize, cx: &App) -> Option<RowSummary> {
        let event = self.store.read(cx).event(seq)?;
        Some(summarize(
            event,
            self.time_mode,
            self.origin,
            self.event_times.get(&seq).copied(),
            self.json_rows.contains(&seq),
        ))
    }

    /// Every line of the event's expanded detail as text, or `None` while it is collapsed.
    pub fn detail_text(&self, seq: usize) -> Option<Vec<String>> {
        let detail = self.expanded.get(&seq)?;
        Some(
            (0..detail.line_count())
                .filter_map(|line| detail.line(line).map(|line| line.text()))
                .collect(),
        )
    }

    /// Expand the event's row, or collapse it when it is expanded.
    pub fn toggle(&mut self, seq: usize, cx: &mut Context<Self>) {
        if self.expanded.remove(&seq).is_none() {
            self.expand(seq, cx);
        }
        cx.notify();
    }

    fn expand(&mut self, seq: usize, cx: &mut Context<Self>) {
        let Some(event) = self.store.read(cx).event(seq) else {
            return;
        };
        let fields = detail_fields(event);
        let Some(message) = event.message() else {
            self.expanded.insert(
                seq,
                Detail {
                    fields,
                    note: None,
                    body: DetailBody::None,
                    spill: None,
                    _task: None,
                },
            );
            return;
        };
        let kind = effective_kind(message, self.json_rows.contains(&seq));
        let (bytes, note, spill) = match &message.payload {
            Payload::Inline(bytes) => (Arc::new(bytes.clone()), None, None),
            Payload::Spilled { path, len, prefix } => {
                let prefix = Arc::new(prefix.clone());
                let shown = format_size(u64::try_from(prefix.len()).unwrap_or(u64::MAX));
                let (note, spill) = if *len > FULL_PAYLOAD_CAP {
                    let note = format!(
                        "Showing the first {shown} of {}. Too large to open in the log; \
                         export the session to read it.",
                        format_size(*len)
                    );
                    (note, None)
                } else {
                    let note = format!("Showing the first {shown} of {}.", format_size(*len));
                    let spill = SpillSource {
                        path: path.clone(),
                        prefix: Arc::clone(&prefix),
                        len: *len,
                        kind,
                        loading: false,
                        error: None,
                    };
                    (note, Some(spill))
                };
                (prefix, Some(SharedString::from(note)), spill)
            }
        };
        let whole = matches!(message.payload, Payload::Inline(_));
        let task = self.format_in_background(seq, kind, bytes, whole, cx);
        self.expanded.insert(
            seq,
            Detail {
                fields,
                note,
                body: DetailBody::Formatting,
                spill,
                _task: Some(task),
            },
        );
    }

    /// Format `bytes` for the event's detail off the foreground. `whole` is false for a
    /// spilled payload's prefix, which is never pretty-printed: a cut JSON document does
    /// not parse.
    fn format_in_background(
        &self,
        seq: usize,
        kind: SessionMessageKind,
        bytes: Arc<Vec<u8>>,
        whole: bool,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let (body, note) = cx
                .background_spawn(async move { format_payload(kind, bytes, whole) })
                .await;
            if let Err(_released) = this.update(cx, |log, cx| {
                if let Some(detail) = log.expanded.get_mut(&seq) {
                    detail.body = body;
                    if note.is_some() {
                        detail.note = note;
                    }
                    cx.notify();
                }
            }) {
                // Handled: the log went away with its window; nobody is left to show
                // the payload to.
            }
        })
    }

    /// Read a spilled payload whole, off the foreground, and show it formatted. A failed
    /// read is shown on the "Open full payload" line, which stays to retry.
    pub fn open_full_payload(&mut self, seq: usize, cx: &mut Context<Self>) {
        let Some(detail) = self.expanded.get_mut(&seq) else {
            return;
        };
        let Some(spill) = detail.spill.as_mut() else {
            return;
        };
        if spill.loading {
            return;
        }
        spill.loading = true;
        spill.error = None;
        let path = spill.path.clone();
        let prefix = Arc::clone(&spill.prefix);
        let prefix_for_retry = Arc::clone(&prefix);
        let len = spill.len;
        let kind = spill.kind;
        detail._task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let bytes = read_spilled(&path, &prefix, len)?;
                    Ok::<_, std::io::Error>(format_payload(kind, Arc::new(bytes), true))
                })
                .await;
            if let Err(_released) = this.update(cx, |log, cx| {
                let Some(detail) = log.expanded.get_mut(&seq) else {
                    return;
                };
                match loaded {
                    Ok((body, note)) => {
                        detail.body = body;
                        detail.note = note;
                        detail.spill = None;
                    }
                    Err(error) => {
                        if let Some(spill) = detail.spill.as_mut() {
                            spill.loading = false;
                            spill.error = Some(
                                format!(
                                    "Could not read the full payload: {error}. Try opening it again."
                                )
                                .into(),
                            );
                        }
                        // This read replaced the prefix's formatting task; when that had
                        // not finished, format the prefix again rather than leave
                        // "Formatting…" up for good.
                        if matches!(detail.body, DetailBody::Formatting) {
                            let task =
                                log.format_in_background(seq, kind, prefix_for_retry, false, cx);
                            if let Some(detail) = log.expanded.get_mut(&seq) {
                                detail._task = Some(task);
                            }
                        }
                    }
                }
                cx.notify();
            }) {
                // Handled: the log went away with its window; nobody is left to show
                // the payload to.
            }
        }));
        cx.notify();
    }

    fn on_store_changed(&mut self, store: Entity<SessionStore>, cx: &mut Context<Self>) {
        let (generation, dropped, end, last_row) = {
            let store = store.read(cx);
            (
                store.generation(),
                store.dropped(),
                store.end_seq(),
                store.filtered().last().copied(),
            )
        };
        let cleared = generation != self.seen_generation;
        if cleared {
            // Cleared: the numbering starts again, so no old expansion may stick to a
            // new event.
            self.expanded.clear();
            self.selected = None;
            self.origin = None;
            self.origin_scanned = 0;
            self.drawn_layout = None;
            self.event_times.clear();
            self.json_rows.clear();
        } else {
            self.keep_scroll_position(dropped);
            // Dropped past the budget: those sequence numbers never come back, so their
            // expansions and selection go with them. The rest keep theirs.
            self.expanded = self.expanded.split_off(&dropped);
            self.selected = self.selected.filter(|&seq| seq >= dropped);
            self.event_times = self.event_times.split_off(&dropped);
            self.json_rows = self.json_rows.split_off(&dropped);
        }
        let first_new = if cleared {
            dropped
        } else {
            self.seen_end.max(dropped)
        };
        self.record_event_times(first_new, end, cx);
        self.delete_dropped_spill_files(&store, cx);
        self.scan_origin(cx);
        if !cleared
            && end > self.seen_end
            && last_row > self.seen_last_row
            && !self.toolbar.paused()
        {
            self.scroll_to_end(cx);
        }
        self.seen_generation = generation;
        self.seen_end = end;
        self.seen_last_row = last_row;
        self.scroll_kept_from = dropped;
        cx.notify();
    }

    /// Stamp the system events from `from` to `end` with the time this log saw them,
    /// and note which of the messages among them are JSON text.
    fn record_event_times(&mut self, from: usize, end: usize, cx: &App) {
        let now = unix_millis_now();
        let store = self.store.read(cx);
        for seq in from..end {
            let Some(event) = store.event(seq) else {
                continue;
            };
            match event.message() {
                None => {
                    self.event_times.entry(seq).or_insert(now);
                }
                Some(message)
                    if message.kind == SessionMessageKind::Text
                        && looks_like_json(message.payload.bytes()) =>
                {
                    self.json_rows.insert(seq);
                }
                Some(_) => {}
            }
        }
    }

    /// Keep the rows on screen where they are when the store dropped the events before
    /// `dropped`: the list's scroll offset is in pixels, so without this every drop at
    /// the top would slide the row being read up by its lines. Lines drawn for dropped
    /// events (their rows and their expansions' details) come off the offset. A log
    /// that follows the newest row scrolls to the end afterwards anyway.
    fn keep_scroll_position(&mut self, dropped: usize) {
        let Some(layout) = &self.drawn_layout else {
            return;
        };
        let removed = layout.lines_of(self.scroll_kept_from, dropped);
        let drawn_lines = layout.line_count();
        if removed == 0 || drawn_lines == 0 {
            return;
        }
        let state = self.scroll.0.borrow();
        let Some(size) = state.last_item_size else {
            return;
        };
        // Every line is one uniform row tall, so the removed lines are their share of
        // the drawn content's height.
        let share = Pixels::from(removed) / Pixels::from(drawn_lines);
        let offset = state.base_handle.offset();
        let shifted = (offset.y + size.contents.height * share).min(Pixels::ZERO);
        state.base_handle.set_offset(point(offset.x, shifted));
    }

    /// Delete the spill files of the events the store dropped past its budget, on a
    /// background task: deleting is file IO (the Clear shape).
    fn delete_dropped_spill_files(&self, store: &Entity<SessionStore>, cx: &mut Context<Self>) {
        let dropped = store.update(cx, |store, _| store.take_dropped_spill_files());
        if !dropped.is_empty() {
            cx.background_spawn(async move { drop(dropped) }).detach();
        }
    }

    /// Scroll the list to its last line.
    pub(crate) fn scroll_to_end(&self, cx: &App) {
        let filtered = self.store.read(cx).filtered();
        let lines = line_count(filtered.len(), &segments(filtered, &self.expanded));
        if let Some(last) = lines.checked_sub(1) {
            self.scroll.scroll_to_item(last, ScrollStrategy::Bottom);
        }
    }

    /// Find the session's first message, looking only at events not searched yet. The
    /// origin stays once found, also after the store drops that message.
    fn scan_origin(&mut self, cx: &App) {
        if self.origin.is_some() {
            return;
        }
        let store = self.store.read(cx);
        let from = self.origin_scanned.saturating_sub(store.dropped());
        self.origin = store
            .events()
            .get(from..)
            .into_iter()
            .flatten()
            .find_map(|event| event.message().map(|message| message.at));
        self.origin_scanned = store.end_seq();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Keys bubbling up from a control inside the log (the time toggle, "Open full
        // payload") belong to that control: Enter there must not toggle the row.
        if event.keystroke.modifiers.modified() || !self.focus_handle.is_focused(window) {
            return;
        }
        let page = self.page_rows();
        let rows = self.store.read(cx).filtered();
        let position = self.selected.and_then(|seq| rows.binary_search(&seq).ok());
        let target = match (event.keystroke.key.as_str(), position) {
            ("pagedown", position) => {
                let last = rows.len().saturating_sub(1);
                rows.get(
                    position
                        .map_or(0, |position| position.saturating_add(page))
                        .min(last),
                )
            }
            ("pageup", Some(position)) => rows.get(position.saturating_sub(page)),
            ("pageup", None) => rows.first(),
            ("down", Some(position)) => rows.get(position + 1).or(rows.get(position)),
            ("down", None) | ("home", _) => rows.first(),
            ("up", Some(position)) => rows.get(position.saturating_sub(1)),
            ("up", None) | ("end", _) => rows.last(),
            ("enter" | "space", _) => {
                if let Some(seq) = self.selected {
                    cx.stop_propagation();
                    self.toggle(seq, cx);
                }
                return;
            }
            _ => return,
        };
        let Some(&seq) = target else {
            cx.stop_propagation();
            return;
        };
        let line = summary_line(rows, &segments(rows, &self.expanded), seq);
        cx.stop_propagation();
        self.selected = Some(seq);
        if let Some(line) = line {
            self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// How many rows PageUp and PageDown move: what the list showed in its last layout,
    /// less one so a row of context stays in view; one before the list was laid out.
    fn page_rows(&self) -> usize {
        let state = self.scroll.0.borrow();
        let (Some(size), Some(layout)) = (state.last_item_size, &self.drawn_layout) else {
            return 1;
        };
        let lines = layout.line_count();
        if lines == 0 || size.contents.height <= Pixels::ZERO {
            return 1;
        }
        let line_height =
            f32::from(size.contents.height) / f32::from(u16::try_from(lines).unwrap_or(u16::MAX));
        let visible = (f32::from(size.item.height) / line_height).floor();
        // A float from layout sizes, floored and clamped to a small positive count.
        let visible = if visible.is_finite() && visible > 1.0 {
            visible.min(10_000.0) as usize
        } else {
            1
        };
        visible.saturating_sub(1).max(1)
    }

    fn render_header(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        if let Some(toolbar) = self.render_compact_toolbar(window, cx) {
            return div()
                .w_full()
                .px(DynamicSpacing::Base04.rems(cx))
                .py(DynamicSpacing::Base02.rems(cx))
                .border_b_1()
                .border_color(cx.theme().colors().border_variant)
                .child(toolbar)
                .into_any_element();
        }
        let (label, next) = match self.time_mode {
            TimeMode::Absolute => ("Absolute time", TimeMode::Relative),
            TimeMode::Relative => ("Relative time", TimeMode::Absolute),
        };
        let view = cx.entity().downgrade();
        let time_mode = Button::new(child_id(&self.base, "time-mode"), label)
            .size(ButtonSize::Compact)
            .start_icon(Icon::new(IconName::Clock).size(IconSize::Small))
            .tooltip(Tooltip::text(match next {
                TimeMode::Relative => "Show the time since the first message",
                TimeMode::Absolute => "Show the time of day (UTC)",
            }))
            .on_click(move |_event, _window, cx| {
                if view
                    .update(cx, |log, cx| log.set_time_mode(next, cx))
                    .is_err()
                {
                    // Handled: the log went away with its window.
                }
            })
            .into_any_element();
        h_flex()
            .w_full()
            .items_start()
            .gap(DynamicSpacing::Base03.rems(cx))
            .px(DynamicSpacing::Base04.rems(cx))
            .py(DynamicSpacing::Base02.rems(cx))
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.render_toolbar(time_mode, window, cx)),
            )
            .into_any_element()
    }
}

impl Focusable for SessionLog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SessionLog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.render_header(window, cx);
        let root = Self::register_toolbar_actions(v_flex().id(child_id(&self.base, "root")), cx);
        let store = self.store.read(cx);
        let focused = self.focus_handle.contains_focused(window, cx);
        let root = root
            .size_full()
            .min_w_0()
            .min_h_0()
            .track_focus(&self.focus_handle)
            .key_context("SessionLog")
            // Uncoloured labels (the message preview) inherit this; without it they fell
            // back to GPUI's black, unreadable in the dark theme.
            .text_color(cx.theme().colors().text)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(header)
            .when_some(dropped_notice(store.dropped()), |root, notice| {
                root.child(
                    div()
                        .flex_none()
                        .min_w_0()
                        .px(DynamicSpacing::Base04.rems(cx))
                        .py(DynamicSpacing::Base02.rems(cx))
                        .child(
                            Banner::new(child_id(&self.base, "dropped-notice"), notice)
                                .severity(Severity::Info),
                        ),
                )
            });
        if store.filtered().is_empty() {
            let empty = if store.is_empty() {
                EmptyState::new(
                    child_id(&self.base, "empty"),
                    IconName::Terminal,
                    "No messages yet",
                )
                .description("Messages sent and received in this session appear here.")
            } else {
                EmptyState::new(
                    child_id(&self.base, "empty"),
                    IconName::Filter,
                    "No matching messages",
                )
                .description("Nothing in this session matches the filter.")
            };
            self.drawn_layout = None;
            if self.toolbar.compact.is_some() {
                return root.child(
                    list_frame(cx)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(empty.compact()),
                );
            }
            return root.child(div().flex_1().min_h_0().child(empty));
        }

        let segments = segments(store.filtered(), &self.expanded);
        let lines = line_count(store.filtered().len(), &segments);
        let layout = Rc::new(Layout {
            rows: Rows::new(store.filtered(), store.dropped(), store.len()),
            segments,
        });
        // Not view state: a record of what this frame lays out, which the scroll
        // correction for dropped events reads (`keep_scroll_position`). Nothing renders
        // from it, so writing it here never needs a notify.
        self.drawn_layout = Some(Rc::clone(&layout));
        let context = Rc::new(LineContext {
            view: cx.entity().downgrade(),
            focus_handle: self.focus_handle.clone(),
            base: self.base.clone(),
            focused,
        });
        let list = VirtualList::new(
            child_id(&self.base, "rows"),
            lines,
            {
                let layout = Rc::clone(&layout);
                let base = self.base.clone();
                move |index| line_id(&base, layout.line(index))
            },
            {
                let view = cx.entity();
                move |index, _window, cx| {
                    let cx: &App = cx;
                    let log = view.read(cx);
                    match layout.line(index) {
                        Some(LineRef::Summary { seq }) => log.render_summary(seq, &context, cx),
                        Some(LineRef::Detail { seq, line }) => {
                            log.render_detail_line(seq, line, &context, cx)
                        }
                        None => div().into_any_element(),
                    }
                }
            },
        )
        .track_scroll(self.scroll.clone());
        if self.toolbar.compact.is_some() {
            // The WebSocket log (Figma 106:2510): the rows sit in one bordered editor
            // box with room under it, so the last row never runs under the status bar.
            return root.child(
                list_frame(cx)
                    .id(child_id(&self.base, "list"))
                    .role(Role::Log)
                    .aria_label(SharedString::new_static("Message log"))
                    .when(focused, |list| {
                        list.border_color(cx.theme().colors().border_focused)
                    })
                    .child(list),
            );
        }
        root.child(
            div()
                .id(child_id(&self.base, "list"))
                .role(Role::Log)
                .aria_label(SharedString::new_static("Message log"))
                .flex_1()
                .min_h_0()
                // The list is one tab stop: its focus ring is always drawn (transparent)
                // so focusing it never moves the rows (the `history_list` shape).
                .border_1()
                .border_color(cx.theme().colors().border_transparent)
                .when(focused, |list| {
                    list.border_color(cx.theme().colors().border_focused)
                })
                .child(list),
        )
    }
}

/// What every rendered line needs from the view.
struct LineContext {
    view: WeakEntity<SessionLog>,
    focus_handle: FocusHandle,
    base: ElementId,
    focused: bool,
}

impl SessionLog {
    fn render_summary(&self, seq: usize, context: &LineContext, cx: &App) -> AnyElement {
        let Some(event) = self.store.read(cx).event(seq) else {
            return div().into_any_element();
        };
        let summary = summarize(
            event,
            self.time_mode,
            self.origin,
            self.event_times.get(&seq).copied(),
            self.json_rows.contains(&seq),
        );
        let expanded = self.expanded.contains_key(&seq);
        let selected = self.selected == Some(seq);
        let label = format!(
            "{} {}, {}, {}{}",
            summary.direction,
            summary.kind,
            summary.size,
            summary.time,
            if expanded { ", expanded" } else { "" }
        );
        let view = context.view.clone();
        let focus_handle = context.focus_handle.clone();
        let preview_tooltip = Tooltip::text(tooltip_text(&summary.preview));
        let colors = cx.theme().colors();
        let compact = self.toolbar.compact.is_some();
        h_flex()
            .id(child_id(&context.base, format!("event-{seq}-summary")))
            .role(Role::Button)
            .aria_label(SharedString::from(label))
            .aria_expanded(expanded)
            .aria_selected(selected)
            .w_full()
            .h(px_to_rems(ROW_HEIGHT_PX))
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base04.rems(cx))
            .px(DynamicSpacing::Base04.rems(cx))
            .border_1()
            .border_color(colors.border_transparent)
            .cursor_pointer()
            .hover(|row| row.bg(colors.ghost_element_hover))
            .when(selected, |row| row.bg(colors.element_selected))
            .when(selected && context.focused && !compact, |row| {
                row.border_color(colors.border_focused)
            })
            // The WebSocket log's rows (Figma 105:22): a divider under each row and a
            // 3 px bar in the direction's colour; the arrow glyph repeats the direction.
            .when(compact, |row| {
                row.relative()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px_to_rems(1.))
                            .bg(colors.border_variant),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px_to_rems(ACCENT_BAR_PX))
                            .bg(direction_color(event).color(cx)),
                    )
            })
            .on_click(move |_event: &ClickEvent, window, cx| {
                window.focus(&focus_handle, cx);
                if view
                    .update(cx, |log, cx| {
                        log.selected = Some(seq);
                        log.toggle(seq, cx);
                    })
                    .is_err()
                {
                    // Handled: the log went away with its window.
                }
            })
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(IconSize::Small)
                .color(Color::Muted),
            )
            .child(
                div()
                    .flex_none()
                    .w(DynamicSpacing::Base16.rems(cx))
                    .child(Label::new(summary.glyph.clone()).color(direction_color(event))),
            )
            .child(fixed_column(summary.time.clone(), TIME_COLUMN_PX))
            .map(|row| {
                if compact {
                    row.child(
                        div()
                            .flex_none()
                            .w(px_to_rems(COMPACT_KIND_COLUMN_PX))
                            .child(kind_chip(event, self.json_rows.contains(&seq), cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px_to_rems(COMPACT_SIZE_COLUMN_PX))
                            .flex()
                            .justify_end()
                            .child(
                                Label::new(summary.size.clone())
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            ),
                    )
                } else {
                    row.child(fixed_column(summary.kind.clone(), KIND_COLUMN_PX))
                        .child(fixed_column(summary.size.clone(), SIZE_COLUMN_PX))
                }
            })
            .child(
                div()
                    .id(child_id(&context.base, format!("event-{seq}-preview")))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(compact, |preview| {
                        preview.pl(DynamicSpacing::Base04.rems(cx)).font_buffer(cx)
                    })
                    .tooltip(preview_tooltip.builder())
                    .child(
                        Label::new(summary.preview)
                            .size(LabelSize::Small)
                            // A label sets its own font: the column's alone doesn't reach it.
                            .when(compact, Label::content_font)
                            .truncate(),
                    ),
            )
            .when(compact && expanded && event.message().is_some(), |row| {
                let view = context.view.clone();
                row.child(
                    IconButton::new(
                        child_id(&context.base, format!("event-{seq}-copy")),
                        IconName::Copy,
                        Tooltip::text("Copy this message's payload"),
                    )
                    .size(ButtonSize::Default)
                    .on_click(move |_event, window, cx| {
                        cx.stop_propagation();
                        if view
                            .update(cx, |log, cx| {
                                log.selected = Some(seq);
                                log.copy_payload(
                                    &pustman_actions::message_log::CopyPayload,
                                    window,
                                    cx,
                                );
                            })
                            .is_err()
                        {
                            // Handled: the log went away with its window.
                        }
                    }),
                )
            })
            .into_any_element()
    }

    fn render_detail_line(
        &self,
        seq: usize,
        line: usize,
        context: &LineContext,
        cx: &App,
    ) -> AnyElement {
        let Some(detail_line) = self.expanded.get(&seq).and_then(|detail| detail.line(line)) else {
            return div().into_any_element();
        };
        let id = child_id(&context.base, format!("event-{seq}-line-{line}-content"));
        let compact = self.toolbar.compact.is_some();
        let event = self.store.read(cx).event(seq);
        let json = compact
            && event
                .and_then(SessionEvent::message)
                .is_some_and(|message| {
                    effective_kind(message, self.json_rows.contains(&seq))
                        == SessionMessageKind::Json
                });
        let bar = compact
            .then(|| event.map(|event| direction_color(event).color(cx)))
            .flatten();
        let row = h_flex()
            .id(id.clone())
            .w_full()
            .h(px_to_rems(ROW_HEIGHT_PX))
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base04.rems(cx))
            .map(|row| {
                if compact {
                    row.pl(px_to_rems(COMPACT_PAYLOAD_INDENT_PX))
                } else {
                    row.pl(DynamicSpacing::Base32.rems(cx))
                }
            })
            .pr(DynamicSpacing::Base04.rems(cx))
            .bg(cx.theme().colors().element_background)
            .when_some(bar, |row, bar| {
                row.relative().child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px_to_rems(ACCENT_BAR_PX))
                        .bg(bar),
                )
            });
        let element = match detail_line {
            DetailLine::Field { label, value } => row
                .child(fixed_column(label.clone(), FIELD_LABEL_PX))
                .child(truncated_text(
                    child_id(&id, "value"),
                    value.clone(),
                    false,
                    cx,
                )),
            DetailLine::Note(note) => row.child(
                Label::new(note.clone())
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .truncate(),
            ),
            DetailLine::Formatting => row.child(
                Label::new(SharedString::new_static("Formatting…"))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            ),
            DetailLine::Text(text) if json => {
                row.child(json_line(child_id(&id, "text"), text.clone(), cx))
            }
            DetailLine::Text(text) => row.child(truncated_text(
                child_id(&id, "text"),
                text.clone(),
                true,
                cx,
            )),
            DetailLine::Hex(text) => row.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .font_buffer(cx)
                    .text_buffer(cx)
                    .text_color(cx.theme().colors().text)
                    .child(text),
            ),
            DetailLine::OpenFull { loading, error } => {
                let view = context.view.clone();
                let label = if error.is_some() {
                    "Try again"
                } else {
                    OPEN_FULL_PAYLOAD
                };
                row.when_some(error.cloned(), |row, error| {
                    row.child(
                        div().flex_1().min_w_0().child(
                            Label::new(error)
                                .size(LabelSize::Small)
                                .color(Color::Error)
                                .truncate(),
                        ),
                    )
                })
                .child(
                    Button::new(child_id(&id, "open-full"), label)
                        .size(ButtonSize::Compact)
                        .start_icon(Icon::new(IconName::File).size(IconSize::Small))
                        .loading(loading)
                        .tooltip(Tooltip::text(
                            "Read the whole payload from disk and show it here",
                        ))
                        .on_click(move |_event, _window, cx| {
                            if view
                                .update(cx, |log, cx| log.open_full_payload(seq, cx))
                                .is_err()
                            {
                                // Handled: the log went away with its window.
                            }
                        }),
                )
            }
        };
        element.into_any_element()
    }
}

/// A list line's stable id: its event's sequence number, and its place in that event's
/// detail for a detail line.
fn line_id(base: &ElementId, line: Option<LineRef>) -> ElementId {
    match line {
        Some(LineRef::Summary { seq }) => child_id(base, format!("event-{seq}")),
        Some(LineRef::Detail { seq, line }) => child_id(base, format!("event-{seq}-line-{line}")),
        None => child_id(base, "missing"),
    }
}

fn fixed_column(text: SharedString, width_px: f32) -> impl IntoElement {
    div()
        .flex_none()
        .w(px_to_rems(width_px))
        .min_w_0()
        .overflow_hidden()
        .child(
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .truncate(),
        )
}

/// A value that may not fit its line: truncated, with the full value in a tooltip.
fn truncated_text(id: ElementId, text: SharedString, monospace: bool, cx: &App) -> AnyElement {
    let tooltip = Tooltip::text(tooltip_text(&text));
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .when(monospace, |this| this.font_buffer(cx).text_buffer(cx))
        .text_color(cx.theme().colors().text)
        .tooltip(tooltip.builder())
        .child(Label::new(text).size(LabelSize::Small).truncate())
        .into_any_element()
}

/// The WebSocket log's frame round the rows (and the empty state): the editor fill, a
/// 1 px border, radius 4, and room under it.
fn list_frame(cx: &App) -> gpui::Stateful<gpui::Div> {
    div()
        .id("session-log-frame")
        .flex_1()
        .min_h_0()
        .mb(DynamicSpacing::Base08.rems(cx))
        .overflow_hidden()
        .bg(cx.theme().colors().editor_background)
        .border_1()
        .border_color(cx.theme().colors().border)
        .rounded(px_to_rems(4.))
}

/// One pretty-printed JSON line, in the buffer font with the theme's syntax colours.
fn json_line(id: ElementId, text: SharedString, cx: &App) -> AnyElement {
    let colors = cx.theme().colors();
    let highlights = json_line_spans(&text)
        .into_iter()
        .map(|(range, token)| {
            let color = match token {
                JsonToken::Key => colors.syntax_key,
                JsonToken::String => colors.syntax_string,
                JsonToken::Number => colors.syntax_number,
                JsonToken::Boolean => colors.syntax_boolean,
                JsonToken::Null => colors.syntax_null,
                JsonToken::Punctuation => colors.syntax_punctuation,
            };
            let style = gpui::HighlightStyle {
                color: Some(color),
                ..gpui::HighlightStyle::default()
            };
            (range, style)
        })
        .collect::<Vec<_>>();
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .font_buffer(cx)
        .text_buffer(cx)
        .text_color(colors.text)
        .child(gpui::StyledText::new(text).with_highlights(highlights))
        .into_any_element()
}

/// The compact row's type chip (Figma: a 40 px rounded rect): the ui Badge colours —
/// text and JSON info, binary warning, events neutral.
fn kind_chip(event: &SessionEvent, is_json: bool, cx: &App) -> AnyElement {
    let kind = match event {
        SessionEvent::Sent(message) | SessionEvent::Received(message) => {
            effective_kind(message, is_json)
        }
        _ => SessionMessageKind::Event,
    };
    let (label, severity) = match kind {
        SessionMessageKind::Text => ("TEXT", Some(Severity::Info)),
        SessionMessageKind::Json => ("JSON", Some(Severity::Info)),
        SessionMessageKind::Binary => ("BIN", Some(Severity::Warning)),
        SessionMessageKind::Event => ("EVENT", None),
    };
    let colors = cx.theme().colors();
    let (background, border, text) = match severity {
        Some(severity) => (
            severity.background(cx),
            severity.border(cx),
            severity.color(cx),
        ),
        None => (
            colors.element_background,
            colors.border_variant,
            colors.text_muted,
        ),
    };
    h_flex()
        .flex_none()
        .min_w(px_to_rems(KIND_CHIP_WIDTH_PX))
        .h(px_to_rems(KIND_CHIP_HEIGHT_PX))
        .px(DynamicSpacing::Base04.rems(cx))
        .justify_center()
        .items_center()
        .rounded(px_to_rems(4.))
        .border_1()
        .border_color(border)
        .bg(background)
        .text_color(text)
        .font_ui(cx)
        .child(
            Label::new(SharedString::new_static(label))
                .size(LabelSize::XSmall)
                .color(Color::Custom(text)),
        )
        .into_any_element()
}

/// A tooltip's text: the value, cut at [`TOOLTIP_CHARS`].
fn tooltip_text(text: &str) -> SharedString {
    match text.char_indices().nth(TOOLTIP_CHARS) {
        Some((cut, _)) => format!("{}…", text.get(..cut).unwrap_or_default()).into(),
        None => SharedString::from(text.to_owned()),
    }
}

fn direction_color(event: &SessionEvent) -> Color {
    match event {
        SessionEvent::Sent(_) => Color::Accent,
        SessionEvent::Received(_) => Color::Success,
        SessionEvent::Error(_) => Color::Error,
        _ => Color::Muted,
    }
}

/// The kind a row shows for `message`: a text frame whose payload is a JSON document
/// (`is_json`, cached by [`SessionLog::record_event_times`]) reads as JSON (labelled,
/// pretty-printed and coloured as one).
pub(crate) fn effective_kind(message: &Message, is_json: bool) -> SessionMessageKind {
    if message.kind == SessionMessageKind::Text && is_json {
        SessionMessageKind::Json
    } else {
        message.kind
    }
}

/// Whether `bytes` is a whole JSON object or array, up to [`JSON_DETECT_CAP`] bytes
/// (larger text stays text rather than parsing megabytes per drawn row).
pub(crate) fn looks_like_json(bytes: &[u8]) -> bool {
    let starts_like_json = bytes
        .iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .is_some_and(|byte| matches!(byte, b'{' | b'['));
    starts_like_json
        && bytes.len() <= JSON_DETECT_CAP
        && serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
}

/// Now, in Unix milliseconds (a [`Message::at`]'s unit).
fn unix_millis_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

fn kind_label(kind: SessionMessageKind) -> &'static str {
    match kind {
        SessionMessageKind::Text => "Text",
        SessionMessageKind::Json => "JSON",
        SessionMessageKind::Binary => "Binary",
        SessionMessageKind::Event => "Event",
    }
}

/// What a row shows for `event`.
fn summarize(
    event: &SessionEvent,
    time_mode: TimeMode,
    origin: Option<u64>,
    event_at: Option<u64>,
    is_json: bool,
) -> RowSummary {
    let event_time = || {
        event_at
            .map(|at| format_time(at, time_mode, origin))
            .unwrap_or_default()
    };
    let (glyph, direction) = match event {
        SessionEvent::Sent(_) => ("↑", "Sent"),
        SessionEvent::Received(_) => ("↓", "Received"),
        _ => ("•", "System"),
    };
    let (time, kind, size, preview) = match event {
        SessionEvent::Sent(message) | SessionEvent::Received(message) => (
            format_time(message.at, time_mode, origin),
            kind_label(effective_kind(message, is_json)).to_owned(),
            format_size(message.size),
            message_preview(message),
        ),
        SessionEvent::Connecting { target } => (
            event_time(),
            "Connecting".to_owned(),
            String::new(),
            one_line(target),
        ),
        SessionEvent::Connected { details } => {
            let mut preview = match details.response_status {
                Some(status) => format!("Connected, status {status}"),
                None => "Connected".to_owned(),
            };
            if let Some(protocol) = &details.protocol {
                preview.push_str(&format!(", protocol {protocol}"));
            }
            (event_time(), "Connected".to_owned(), String::new(), preview)
        }
        SessionEvent::Error(error) => (
            event_time(),
            "Error".to_owned(),
            String::new(),
            one_line(&error.message),
        ),
        SessionEvent::Closed { reason } => (
            event_time(),
            "Closed".to_owned(),
            String::new(),
            close_text(reason),
        ),
    };
    RowSummary {
        glyph: SharedString::new_static(glyph),
        direction: SharedString::new_static(direction),
        time: time.into(),
        kind: kind.into(),
        size: size.into(),
        preview: preview.into(),
    }
}

fn format_time(at: u64, time_mode: TimeMode, origin: Option<u64>) -> String {
    match time_mode {
        TimeMode::Relative => {
            let since = at.saturating_sub(origin.unwrap_or(at));
            format!("+{}", format_duration(Duration::from_millis(since)))
        }
        TimeMode::Absolute => {
            match OffsetDateTime::from_unix_timestamp_nanos(i128::from(at) * 1_000_000) {
                Ok(time) => format!(
                    "{:02}:{:02}:{:02}.{:03}",
                    time.hour(),
                    time.minute(),
                    time.second(),
                    time.millisecond()
                ),
                Err(_) => String::new(),
            }
        }
    }
}

/// The payload's first line's worth, newlines folded, with a Socket.IO event's name in
/// front.
fn message_preview(message: &Message) -> String {
    let bytes = message.payload.bytes();
    let payload = if message.kind == SessionMessageKind::Binary {
        let shown = bytes.get(..BINARY_PREVIEW_BYTES).unwrap_or(bytes);
        let mut hex = HexRows::new(Arc::new(shown.to_vec()))
            .row(0)
            .map(|row| row.hex.trim_end().to_owned())
            .unwrap_or_default();
        if bytes.len() > BINARY_PREVIEW_BYTES {
            hex.push('…');
        }
        hex
    } else {
        let cut = bytes.get(..PREVIEW_CHARS * 4).unwrap_or(bytes);
        one_line(&String::from_utf8_lossy(cut))
    };
    match &message.fields {
        ProtocolFields::SocketIo { event, .. } => format!("{event} {payload}"),
        _ => payload,
    }
}

/// `text` on one line, at most [`PREVIEW_CHARS`] characters.
fn one_line(text: &str) -> String {
    let mut line: String = text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(PREVIEW_CHARS)
        .collect();
    if text.chars().nth(PREVIEW_CHARS).is_some() {
        line.push('…');
    }
    line
}

fn close_text(reason: &CloseReason) -> String {
    match reason {
        CloseReason::Client => "Closed by the client".to_owned(),
        CloseReason::Lost => "Connection lost".to_owned(),
        CloseReason::Refused { status } => format!("Upgrade refused (HTTP {status})"),
        CloseReason::Server { code, reason } => match code {
            Some(code) if reason.is_empty() => format!("Closed by the server, code {code}"),
            Some(code) => format!("Closed by the server, code {code}: {}", one_line(reason)),
            None => format!("Closed by the server: {}", one_line(reason)),
        },
    }
}

/// The labelled fields an expanded row shows above its payload: the protocol's own
/// fields for a message, the lifecycle details for a system event.
fn detail_fields(event: &SessionEvent) -> Vec<(SharedString, SharedString)> {
    let mut fields: Vec<(&'static str, String)> = Vec::new();
    match event {
        SessionEvent::Sent(message) | SessionEvent::Received(message) => {
            fields.push(("Size", format_size(message.size)));
            match &message.fields {
                ProtocolFields::None => {}
                ProtocolFields::SocketIo { event, ack_id } => {
                    fields.push(("Event", event.clone()));
                    fields.push((
                        "Ack ID",
                        ack_id.map_or_else(|| "none".to_owned(), |id| id.to_string()),
                    ));
                }
                ProtocolFields::Grpc { message_index } => {
                    fields.push(("Message index", message_index.to_string()));
                }
                ProtocolFields::Sse { event, id, retry } => {
                    if let Some(event) = event {
                        fields.push(("Event", event.clone()));
                    }
                    if let Some(id) = id {
                        fields.push(("ID", id.clone()));
                    }
                    if let Some(retry) = retry {
                        fields.push(("Retry", format!("{retry} ms")));
                    }
                }
                ProtocolFields::WebSocket { opcode } => {
                    fields.push(("Opcode", opcode.as_str().to_owned()));
                }
            }
        }
        SessionEvent::Connecting { target } => fields.push(("Target", target.clone())),
        SessionEvent::Connected { details } => {
            if let Some(status) = details.response_status {
                fields.push(("Status", status.to_string()));
            }
            if let Some(protocol) = &details.protocol {
                fields.push(("Protocol", protocol.clone()));
            }
            for (name, value) in &details.request_headers {
                fields.push(("Request header", format!("{name}: {value}")));
            }
            for (name, value) in &details.response_headers {
                fields.push(("Response header", format!("{name}: {value}")));
            }
        }
        SessionEvent::Error(error) => fields.push(("Error", error.message.clone())),
        SessionEvent::Closed { reason } => fields.push(("Reason", close_text(reason))),
    }
    fields
        .into_iter()
        .map(|(label, value)| (SharedString::new_static(label), cut_line(&value)))
        .collect()
}

/// The detail body for a payload, and a note when it is not shown as its kind asks.
/// Heavy work: runs on a background task.
fn format_payload(
    kind: SessionMessageKind,
    bytes: Arc<Vec<u8>>,
    whole: bool,
) -> (DetailBody, Option<SharedString>) {
    if kind == SessionMessageKind::Binary {
        return (DetailBody::Hex(Arc::new(HexRows::new(bytes))), None);
    }
    if bytes.is_empty() {
        return (
            DetailBody::Lines(Arc::new(Vec::new())),
            Some(SharedString::new_static("The payload is empty.")),
        );
    }
    let mut note = None;
    let json = matches!(kind, SessionMessageKind::Json | SessionMessageKind::Event);
    if whole && json && bytes.len() > PRETTY_CAP {
        let size = format_size(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        note = Some(format!("Too large to pretty-print ({size}); shown as text.").into());
    } else if whole && json {
        match Formatter::Json.format(&bytes) {
            Ok(pretty) => return (text_lines(&pretty), None),
            Err(error) if kind == SessionMessageKind::Json => {
                note = Some(format!("Shown as text: {error}.").into());
            }
            Err(_) => {}
        }
    }
    (text_lines(&String::from_utf8_lossy(&bytes)), note)
}

fn text_lines(text: &str) -> DetailBody {
    DetailBody::Lines(Arc::new(text.lines().map(cut_line).collect()))
}

/// A spilled payload whole: its in-memory `prefix`, then its file, in one buffer sized
/// once and never read past [`FULL_PAYLOAD_CAP`] however the file has grown. Blocking IO:
/// run it on a background task.
pub(crate) fn read_spilled(path: &Path, prefix: &[u8], len: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(usize::try_from(len.min(FULL_PAYLOAD_CAP)).unwrap_or(0));
    bytes.extend_from_slice(prefix);
    let held = u64::try_from(prefix.len()).unwrap_or(u64::MAX);
    std::fs::File::open(path)?
        .take(FULL_PAYLOAD_CAP.saturating_sub(held))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// `line`, cut at [`LINE_CHARS`] with a note of how many characters were left out, so
/// no single line is shaped whole on the foreground.
fn cut_line(line: &str) -> SharedString {
    match line.char_indices().nth(LINE_CHARS) {
        Some((cut, _)) => {
            let kept = line.get(..cut).unwrap_or_default();
            let left_out = line.get(cut..).unwrap_or_default().chars().count();
            format!("{kept}… ({left_out} more characters)").into()
        }
        None => SharedString::from(line.to_owned()),
    }
}

#[cfg(test)]
#[path = "session_log_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "session_log_polish_tests.rs"]
mod polish_tests;

#[cfg(test)]
#[path = "session_log_page_keys_tests.rs"]
mod page_keys_tests;

#[cfg(test)]
#[path = "session_log_retry_tests.rs"]
mod retry_tests;

#[cfg(test)]
#[path = "session_log_clear_time_tests.rs"]
mod clear_time_tests;
