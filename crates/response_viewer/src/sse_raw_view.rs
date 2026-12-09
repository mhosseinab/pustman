//! The SSE Raw view (board "SPEC · SSE · Raw view"): an event-stream response's
//! Body pane gets an Events | Raw segmented switch. Raw shows the bytes exactly as they
//! arrived — `:` comment lines muted, CR bytes as muted `␍` markers, LF ending a line,
//! nothing reformatted — from the stream's bounded ring
//! (`http_engine::event_stream::RAW_BUFFER_BYTES`). When older bytes fell off the ring a
//! warning banner above the text says how many.
//!
//! Each view keeps its own scroll: both stay alive while the other shows, so switching
//! never resets either. The Raw view follows the stream while it is scrolled to the end.
//!
//! `Decision:` the lines are rebuilt from the ring's snapshot when it changes (a coalesced
//! signal from the pump), on the background executor, at most once per
//! [`REFRESH_INTERVAL`], and only while Raw shows — hidden, a change marks the lines
//! stale and showing loads them. A line is keyed by its absolute byte offset in the
//! stream, which never changes as the ring drops its front; at most [`MAX_LINE_BYTES`] of
//! it is drawn, the rest counted in a muted suffix.
//!
//! `Decision:` the switch lives in a pane of its own ([`SseBodyPane`]) that wraps the
//! existing [`EventStreamView`] untouched. Events draws its own status line and Stop; in
//! Raw the pane draws the same status and Stop above the text.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use gpui::{Entity, Role, ScrollStrategy, Subscription, Task, UniformListScrollHandle, Window};
use http_engine::event_stream::{EventStream, RAW_BUFFER_BYTES, RawSnapshot};
use ui::components::tab::Tab;
use ui::components::tab_bar::{TabBar, TabBarEvent};
use ui::prelude::*;
use ui::{VirtualList, format_size};

use crate::EventStreamView;
use crate::child_id;
use crate::event_stream_view::StreamState;

/// The debug selector of the Raw pane's text.
pub const RAW_TEXT_SELECTOR: &str = "sse-raw-text";

/// The debug selector of the truncated-output banner; its text rides on a second
/// selector (`{RAW_TRUNCATED_SELECTOR}-{text}`).
pub const RAW_TRUNCATED_SELECTOR: &str = "sse-raw-truncated";

/// The debug selector of the Raw mode's status line; its text rides on a second
/// selector (`{RAW_STATUS_SELECTOR}-{text}`).
pub const RAW_STATUS_SELECTOR: &str = "sse-raw-status";

/// The debug selector of the Raw mode's Stop button.
pub const RAW_STOP_SELECTOR: &str = "sse-raw-stop";

/// What the Raw view says before any byte arrived.
pub const RAW_EMPTY_TEXT: &str = "No bytes received yet.";

/// The marker a CR byte is drawn as.
pub const CR_MARKER: &str = "␍";

/// The most bytes of one line that are drawn; the rest is counted, not shown.
pub const MAX_LINE_BYTES: usize = 4 * 1024;

/// The least time between two loads, so a fast stream redraws at most ~20 times a second.
const REFRESH_INTERVAL: Duration = Duration::from_millis(50);

/// One run of a line's shown text: text as received, or consecutive CR markers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawRun {
    /// The run's byte range in [`RawLine::text`].
    pub range: Range<usize>,
    pub is_carriage_return: bool,
}

/// One received line, without its LF.
#[derive(Clone, PartialEq, Eq)]
pub struct RawLine {
    /// Where the line starts in the whole stream: its stable key.
    pub offset: u64,
    /// An SSE comment (`:` first), drawn muted.
    pub is_comment: bool,
    /// The shown text: at most [`MAX_LINE_BYTES`] of the line, each CR as [`CR_MARKER`].
    pub text: SharedString,
    pub runs: Vec<RawRun>,
    /// The line's bytes past [`MAX_LINE_BYTES`], not shown.
    pub hidden_bytes: usize,
}

// The text is a server payload, never logged: Debug says only sizes and offsets.
impl fmt::Debug for RawLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawLine")
            .field("offset", &self.offset)
            .field("is_comment", &self.is_comment)
            .field("text_len", &self.text.len())
            .field("runs", &self.runs.len())
            .field("hidden_bytes", &self.hidden_bytes)
            .finish()
    }
}

impl RawLine {
    /// The line as shown, without the hidden-bytes suffix.
    pub fn display_text(&self) -> String {
        self.text.to_string()
    }

    fn new(offset: u64, line: &[u8]) -> Self {
        let shown = line.get(..MAX_LINE_BYTES).unwrap_or(line);
        let mut text = String::with_capacity(shown.len());
        let mut runs: Vec<RawRun> = Vec::new();
        for (index, part) in shown.split(|&byte| byte == b'\r').enumerate() {
            if index > 0 {
                let start = text.len();
                text.push_str(CR_MARKER);
                match runs.last_mut() {
                    Some(run) if run.is_carriage_return && run.range.end == start => {
                        run.range.end = text.len();
                    }
                    _ => runs.push(RawRun {
                        range: start..text.len(),
                        is_carriage_return: true,
                    }),
                }
            }
            if !part.is_empty() {
                let start = text.len();
                text.push_str(&String::from_utf8_lossy(part));
                runs.push(RawRun {
                    range: start..text.len(),
                    is_carriage_return: false,
                });
            }
        }
        Self {
            offset,
            is_comment: line.first() == Some(&b':'),
            text: text.into(),
            runs,
            hidden_bytes: line.len().saturating_sub(shown.len()),
        }
    }
}

/// `snapshot`'s bytes as lines: LF ends a line; a trailing LF opens no empty last line.
///
/// Once the ring has dropped its front, the bytes before the first LF are the tail of a
/// line whose start is gone: they are left out, so no line reads a mid-line byte as its
/// first (a `:` would pass for a comment) and the first shown line keeps its offset —
/// its element id — while later drops cut further into the cut line. The banner already
/// says earlier output is missing.
pub fn raw_lines(snapshot: &RawSnapshot) -> Vec<RawLine> {
    let bytes = snapshot.bytes.as_slice();
    let offset = |start: usize| {
        snapshot
            .dropped
            .saturating_add(u64::try_from(start).unwrap_or(u64::MAX))
    };
    let mut lines = Vec::new();
    let mut start = 0usize;
    if snapshot.is_truncated() {
        match bytes.iter().position(|&byte| byte == b'\n') {
            Some(first_end) => start = first_end + 1,
            // No line start at all in the ring: everything held is one cut line. It is
            // shown, never as a comment: its first byte is not the line's.
            None => {
                let mut line = RawLine::new(snapshot.dropped, bytes);
                line.is_comment = false;
                lines.push(line);
                return lines;
            }
        }
    }
    for (index, &byte) in bytes.iter().enumerate().skip(start) {
        if byte == b'\n' {
            let line = bytes.get(start..index).unwrap_or_default();
            lines.push(RawLine::new(offset(start), line));
            start = index + 1;
        }
    }
    if start < bytes.len() {
        let line = bytes.get(start..).unwrap_or_default();
        lines.push(RawLine::new(offset(start), line));
    }
    lines
}

/// What the banner says when older bytes were dropped.
pub fn truncated_text(dropped: u64) -> String {
    format!(
        "Showing the last {} — {} of earlier output was dropped.",
        buffer_size_text(RAW_BUFFER_BYTES),
        format_size(dropped),
    )
}

/// The ring's capacity as the banner names it: a round size in whole units ("1 MB"),
/// since it is a limit and not a measurement; anything else as [`format_size`] says it.
fn buffer_size_text(bytes: usize) -> String {
    const MEGABYTE: usize = 1024 * 1024;
    if bytes >= MEGABYTE && bytes.is_multiple_of(MEGABYTE) {
        format!("{} MB", bytes / MEGABYTE)
    } else {
        format_size(u64::try_from(bytes).unwrap_or(u64::MAX))
    }
}

/// The bytes of an event stream, as received.
pub struct SseRawView {
    base: ElementId,
    stream: EventStream,
    lines: Arc<Vec<RawLine>>,
    dropped: u64,
    scroll: UniformListScrollHandle,
    /// Hidden, a change only marks the lines stale; showing loads them.
    visible: bool,
    /// The ring changed since the lines were last loaded.
    stale: bool,
    /// Bumped per load: a load that finishes under a newer one is dropped.
    generation: u64,
    /// The running load and its cooldown; while it runs, a change only marks stale.
    loading: Option<Task<()>>,
    _follow: Task<()>,
}

impl SseRawView {
    pub fn new(stream: EventStream, cx: &mut Context<Self>) -> Self {
        let mut changes = stream.raw_changes();
        let follow = cx.spawn(async move |view, cx| {
            while changes.next().await.is_some() {
                if view.update(cx, |view, cx| view.changed(cx)).is_err() {
                    return;
                }
            }
            // The stream ended: its last bytes may have landed after the last signal.
            if view.update(cx, |view, cx| view.changed(cx)).is_err() {
                // The view went first; nothing to show.
            }
        });
        Self {
            base: ElementId::from(("sse-raw", cx.entity_id())),
            stream,
            lines: Arc::new(Vec::new()),
            dropped: 0,
            scroll: UniformListScrollHandle::new(),
            visible: false,
            stale: true,
            generation: 0,
            loading: None,
            _follow: follow,
        }
    }

    pub fn lines(&self) -> &[RawLine] {
        &self.lines
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The ring changed since the lines were last loaded.
    pub fn is_stale(&self) -> bool {
        self.stale
    }

    pub fn scroll_handle(&self) -> &UniformListScrollHandle {
        &self.scroll
    }

    /// The element id of the line starting at stream byte `offset`.
    pub fn line_element_id(&self, offset: u64) -> ElementId {
        line_id(&self.base, offset)
    }

    /// Shown or hidden by the pane; showing loads what changed while hidden.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        if visible && self.stale {
            self.load(cx);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        if self.visible {
            self.load(cx);
        }
    }

    /// Split the ring's snapshot into lines off the foreground, then cool down for
    /// [`REFRESH_INTERVAL`] before loading what changed meanwhile.
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            return;
        }
        self.stale = false;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let split = cx.background_spawn({
            let stream = self.stream.clone();
            async move {
                let snapshot = stream.raw();
                (snapshot.dropped, raw_lines(&snapshot))
            }
        });
        self.loading = Some(cx.spawn(async move |view, cx| {
            let (dropped, lines) = split.await;
            let applied = view.update(cx, |view, cx| {
                if view.generation == generation {
                    view.apply(dropped, lines, cx);
                }
            });
            if applied.is_err() {
                return;
            }
            cx.background_executor().timer(REFRESH_INTERVAL).await;
            let reloaded = view.update(cx, |view, cx| {
                view.loading = None;
                if view.stale && view.visible {
                    view.load(cx);
                }
            });
            if reloaded.is_err() {
                // The view went during the cooldown; nothing to load.
            }
        }));
    }

    fn apply(&mut self, dropped: u64, lines: Vec<RawLine>, cx: &mut Context<Self>) {
        let following = self.is_at_end();
        self.dropped = dropped;
        self.lines = Arc::new(lines);
        if following && let Some(last) = self.lines.len().checked_sub(1) {
            self.scroll.scroll_to_item(last, ScrollStrategy::Bottom);
        }
        cx.notify();
    }

    /// Scrolled to the end (or never laid out): new bytes keep the view at the end.
    fn is_at_end(&self) -> bool {
        let state = self.scroll.0.borrow();
        let Some(size) = state.last_item_size else {
            return true;
        };
        let offset = state.base_handle.offset();
        -offset.y + size.item.height + px(1.) >= size.contents.height
    }
}

fn line_id(base: &ElementId, offset: u64) -> ElementId {
    child_id(base, format!("line-{offset}"))
}

impl Render for SseRawView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = self.base.clone();
        let banner = (self.dropped > 0).then(|| {
            let text = truncated_text(self.dropped);
            let text_selector = format!("{RAW_TRUNCATED_SELECTOR}-{text}");
            div()
                .debug_selector(|| RAW_TRUNCATED_SELECTOR.to_owned())
                .child(div().debug_selector(move || text_selector).child(
                    Banner::new(child_id(&base, "truncated"), text).severity(Severity::Warning),
                ))
        });
        let body = if self.lines.is_empty() {
            EmptyState::new(
                child_id(&base, "empty"),
                IconName::Info,
                SharedString::new_static(RAW_EMPTY_TEXT),
            )
            .compact()
            .into_any_element()
        } else {
            let lines = Arc::clone(&self.lines);
            let keys = Arc::clone(&self.lines);
            let key_base = base.clone();
            VirtualList::new(
                child_id(&base, "lines"),
                self.lines.len(),
                move |index| {
                    let offset = keys.get(index).map_or(0, |line| line.offset);
                    line_id(&key_base, offset)
                },
                move |index, _window, cx| render_line(lines.get(index), cx),
            )
            .track_scroll(self.scroll.clone())
            .into_any_element()
        };
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .gap(DynamicSpacing::Base04.rems(cx))
            .children(banner)
            .child(
                div()
                    .id(child_id(&base, "text"))
                    .debug_selector(|| RAW_TEXT_SELECTOR.to_owned())
                    .aria_label(SharedString::new_static("Raw stream bytes"))
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .rounded_md()
                    .bg(cx.theme().colors().editor_background)
                    .py(DynamicSpacing::Base04.rems(cx))
                    .child(body),
            )
    }
}

fn render_line(line: Option<&RawLine>, cx: &mut App) -> AnyElement {
    let Some(line) = line else {
        return div().into_any_element();
    };
    let colors = cx.theme().colors();
    let (text, muted) = (colors.text, colors.text_muted);
    let line_color = if line.is_comment { muted } else { text };
    h_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .px(DynamicSpacing::Base08.rems(cx))
        .font_buffer(cx)
        .text_buffer(cx)
        .whitespace_nowrap()
        .text_color(line_color)
        .children(line.runs.iter().map(|run| {
            let piece = div().child(SharedString::from(
                line.text
                    .get(run.range.clone())
                    .unwrap_or_default()
                    .to_owned(),
            ));
            if run.is_carriage_return {
                piece.text_color(muted)
            } else {
                piece
            }
        }))
        .when(line.hidden_bytes > 0, |row| {
            let hidden = u64::try_from(line.hidden_bytes).unwrap_or(u64::MAX);
            row.child(
                div()
                    .text_color(muted)
                    .child(SharedString::from(format!("… +{}", format_size(hidden)))),
            )
        })
        .into_any_element()
}

/// Which view of the stream shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SseMode {
    Events,
    Raw,
}

/// The event-stream Body pane: the Events | Raw switch over the two views.
pub struct SseBodyPane {
    base: ElementId,
    mode: SseMode,
    mode_bar: Entity<TabBar>,
    events: Entity<EventStreamView>,
    raw: Entity<SseRawView>,
    stream: EventStream,
    _subscriptions: Vec<Subscription>,
}

impl SseBodyPane {
    pub fn new(
        events: Entity<EventStreamView>,
        stream: EventStream,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = ElementId::from(("sse-mode", cx.entity_id()));
        let mode_bar = cx.new(|cx| {
            TabBar::new(cx).segmented().with_tabs(vec![
                Tab::new(child_id(&base, "events"), "Events"),
                Tab::new(child_id(&base, "raw"), "Raw"),
            ])
        });
        let mode_subscription = cx.subscribe(&mode_bar, |pane, bar, event: &TabBarEvent, cx| {
            let index = match event {
                TabBarEvent::Selected { index } | TabBarEvent::Activated { index } => *index,
            };
            if index != bar.read(cx).selected() {
                return;
            }
            let mode = if index == 1 {
                SseMode::Raw
            } else {
                SseMode::Events
            };
            pane.show(mode, cx);
        });
        // The Raw status line follows the Events view's stream state.
        let events_observation = cx.observe(&events, |_, _, cx| cx.notify());
        let raw = cx.new(|cx| SseRawView::new(stream.clone(), cx));
        Self {
            base,
            mode: SseMode::Events,
            mode_bar,
            events,
            raw,
            stream,
            _subscriptions: vec![mode_subscription, events_observation],
        }
    }

    pub fn mode(&self) -> SseMode {
        self.mode
    }

    /// Show `mode`, as a click on its segment does.
    pub fn set_mode(&mut self, mode: SseMode, cx: &mut Context<Self>) {
        let index = match mode {
            SseMode::Events => 0,
            SseMode::Raw => 1,
        };
        self.mode_bar
            .update(cx, |bar, cx| bar.set_selected(index, cx));
        self.show(mode, cx);
    }

    fn show(&mut self, mode: SseMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.raw
            .update(cx, |raw, cx| raw.set_visible(mode == SseMode::Raw, cx));
        cx.notify();
    }

    pub fn raw(&self) -> &Entity<SseRawView> {
        &self.raw
    }

    pub fn events(&self) -> &Entity<EventStreamView> {
        &self.events
    }

    /// The Events view's status and Stop, for Raw mode.
    fn render_raw_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let events = self.events.read(cx);
        let streaming = *events.state() == StreamState::Streaming && !self.stream.is_stopped();
        let text = events.status_text();
        let text_selector = format!("{RAW_STATUS_SELECTOR}-{text}");
        let label = SharedString::from(text);
        h_flex()
            .w_full()
            .min_w_0()
            .gap(DynamicSpacing::Base04.rems(cx))
            .child(
                h_flex()
                    .id(child_id(&self.base, "raw-status"))
                    .debug_selector(|| RAW_STATUS_SELECTOR.to_owned())
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .flex_1()
                    .min_w_0()
                    .child(
                        div().min_w_0().debug_selector(move || text_selector).child(
                            Label::new(label)
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    ),
            )
            .when(streaming, |row| {
                let stream = self.stream.clone();
                row.child(
                    div().debug_selector(|| RAW_STOP_SELECTOR.to_owned()).child(
                        Button::new(child_id(&self.base, "raw-stop"), "Stop")
                            .style(ButtonStyle::Outlined)
                            .size(ButtonSize::Compact)
                            .tooltip(Tooltip::text("Stop the event stream"))
                            .on_click(move |_event, _window, _cx| stream.stop()),
                    ),
                )
            })
            .into_any_element()
    }
}

impl Render for SseBodyPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let raw_status = (self.mode == SseMode::Raw).then(|| self.render_raw_status(cx));
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .gap(DynamicSpacing::Base04.rems(cx))
            .child(h_flex().child(self.mode_bar.clone()))
            .children(raw_status)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .map(|pane| match self.mode {
                        SseMode::Events => pane.child(self.events.clone()),
                        SseMode::Raw => pane.child(self.raw.clone()),
                    }),
            )
    }
}

#[cfg(test)]
#[path = "sse_raw_view_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sse_raw_view_banner_tests.rs"]
mod banner_tests;

#[cfg(test)]
#[path = "sse_raw_view_partial_tests.rs"]
mod partial_tests;

#[cfg(test)]
#[path = "sse_raw_view_fit_tests.rs"]
mod fit_tests;

#[cfg(test)]
#[path = "sse_raw_view_follow_tests.rs"]
mod follow_tests;
