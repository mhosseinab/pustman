//! The Message log's store (REQ-LOG-03/04): every [`SessionEvent`] of one streaming
//! session, held with bounded memory and indexed for the log's filter.
//!
//! - A payload over [`SPILL_THRESHOLD`] goes through `http_engine`'s [`SpillWriter`]: its
//!   first [`PREVIEW_LEN`] bytes stay in memory as the preview, the rest lives in a 0600
//!   temp file the store owns through its [`SpilledFile`]. `Payload::Spilled::path` names
//!   that file, which holds the bytes *after* the prefix (the `ResponseBody::Spilled`
//!   convention), and `len` is the whole payload's size.
//! - The filter's matching rows are computed by [`SessionStore::set_filter`] and extended
//!   by each [`SessionStore::push`]: the view reads [`SessionStore::filtered`] and never
//!   searches in `render`.
//! - Dropping the store deletes the temp files: the last [`SpilledFile`] handle drops,
//!   and its `TempPath` removes the file (`spill.rs`). [`SessionStore::clear`] hands the
//!   handles back so the caller drops them off the foreground.
//! - [`SessionStore::snapshot`] copies the events and shares the spill files, so an
//!   export on a background task reads files a concurrent clear cannot delete.
//! - [`SessionStore::export_jsonl`] writes one [`to_jsonl_line`] per event. A spilled
//!   payload is copied from its file in chunks into the line, never loaded whole.
//!
//! `Decision:` every event is redacted with the session's [`SecretValues`] when it is
//! pushed, before anything is spilled, indexed or exported: the store, its temp files, its
//! search and its export only ever hold masked text. The store redacts each message it is
//! handed whole; a protocol that delivers a message in fragments (WebSocket continuation
//! frames, SSE chunks) must push the reassembled message, or a secret split across
//! fragments escapes the mask (`api_model::session` module docs). Binary payloads are kept
//! as they are, as `SessionEvent::redacted` does.
//!
//! `Decision:` [`SessionStore::push`] is async because the spill writes are `tokio::fs`
//! futures: it runs on a tokio runtime (`gpui_tokio` in the app), never on the foreground.
//! [`SessionStore::export_jsonl`] is a blocking write for a background task.
//!
//! `Decision:` the filter is a [`SessionFilter`] set once and read many times
//! ([`SessionStore::set_filter`] / [`SessionFilter`]) rather than a function recomputing
//! `Vec<usize>` per call, so it is computed when data changes and never in `render`. Text
//! search is case-insensitive and looks at the bytes held in memory (a spilled payload's
//! preview), the target, error text, close reason and protocol event names.
//!
//! `Decision:` an exported spilled payload carries the whole payload, so its line is the
//! line the same message held inline would have: no `spilled`/`len` markers, `utf8` when
//! the whole payload is valid UTF-8 text and `base64` otherwise.
//!
//! The store is a ring: past its [`SessionBudget`] — [`MAX_HELD_BYTES`] of
//! everything it holds in memory and [`MAX_HELD_EVENTS`] events — it drops its oldest
//! events and counts them ([`SessionStore::dropped`]). An event's sequence number is
//! its place in the session since the last clear, so it never shifts onto another event
//! when older ones are dropped: [`SessionStore::event`] looks one up, and
//! [`SessionStore::filtered`] lists sequence numbers. A dropped event's spill file waits
//! in the store until the host takes it ([`SessionStore::take_dropped_spill_files`]) and
//! drops it on a background task, as it does with [`SessionStore::clear`]'s.
//!
//! `Decision:` the budget is 64 MiB and 100,000 events. 100,000 is REQ-LOG-04's
//! session size, so a session the requirement names is never cut; 64 MiB holds those
//! 100,000 events at 600 bytes each, or 16,000 events at a full 4 KB, and keeps a
//! 1,000-events-per-second stream of 1 KB events to about a minute of history at a memory
//! cost a desktop app can carry per open stream. The bytes counted are everything the
//! store's events own on the heap that a sender controls: inline payloads, spilled
//! previews and their paths, protocol fields (SSE event name and id, Socket.IO event),
//! handshake headers, targets, error text and close reasons. Fixed per-event overhead and
//! allocation slack (a `Vec`'s spare capacity) are not counted; the event count bounds
//! them instead.
//!
//! `Decision:` dropping is exact (the oldest event goes as soon as the budget is passed),
//! not in batches, and costs amortized O(1): a dropped slot is emptied in place and the
//! held events move down only once half the buffer is dropped slots, so
//! [`SessionStore::events`] stays a slice.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use api_model::{
    CloseReason, Message, Payload, ProtocolFields, SecretValues, SessionError, SessionEvent,
    SessionMessageKind, to_jsonl_line,
};
use base64::Engine as _;
use http_engine::{ResponseBody, SpillWriter, SpilledFile};
use regex::bytes::{Regex, RegexBuilder};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::Value;

/// A payload larger than this is spilled to a temp file (REQ-LOG-04: "over 1 MB").
pub const SPILL_THRESHOLD: usize = 1024 * 1024;

/// How much of a spilled payload stays in memory for the log's preview.
pub const PREVIEW_LEN: usize = 4 * 1024;

/// The store's default byte budget over everything its events hold in memory.
pub const MAX_HELD_BYTES: usize = 64 * 1024 * 1024;

/// The store's default event budget: REQ-LOG-04's 100,000 events.
pub const MAX_HELD_EVENTS: usize = 100_000;

/// How much one [`SessionStore`] may hold before it drops its oldest events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionBudget {
    /// The most bytes its events may hold in memory ([`SessionStore::held_bytes`]).
    pub max_bytes: usize,
    /// The most events it holds.
    pub max_events: usize,
}

impl Default for SessionBudget {
    fn default() -> Self {
        Self {
            max_bytes: MAX_HELD_BYTES,
            max_events: MAX_HELD_EVENTS,
        }
    }
}

/// How much of a spill file the export reads at a time.
const READ_CHUNK: usize = 64 * 1024;

/// Which way a message went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionDirection {
    Sent,
    Received,
}

/// The Message log's filter (REQ-LOG-03). `None` and empty text match everything; a
/// direction or kind matches messages only, never connection or error events.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionFilter {
    pub direction: Option<SessionDirection>,
    pub kind: Option<SessionMessageKind>,
    pub text: String,
}

/// Every held event of one session, its temp files and the filter's matching rows.
///
/// A host that uses the store without a [`SessionLog`](crate::session_log::SessionLog)
/// must call [`Self::take_dropped_spill_files`] after pushes and drop what it returns off
/// the foreground; otherwise the dropped events' spill files stay on disk until the
/// store is cleared or dropped.
pub struct SessionStore {
    secrets: SecretValues,
    budget: SessionBudget,
    /// The held events from `events_head` on; the slots before it are dropped events,
    /// emptied, waiting for [`compact_front`] to reclaim them.
    events: Vec<SessionEvent>,
    events_head: usize,
    /// The owners of the spilled payloads' temp files, with their events' sequence
    /// numbers, oldest first: dropping one deletes its file.
    spill_files: VecDeque<(usize, SpilledFile)>,
    /// Dropped events' spill files, for the host to delete off the foreground.
    dropped_spill_files: Vec<SpilledFile>,
    inline_bytes: usize,
    held_bytes: usize,
    /// How many events were dropped since the last clear: the first held sequence number.
    dropped: usize,
    /// Changes on every clear, so a view tells a clear from a drop.
    generation: u64,
    filter: SessionFilter,
    /// The message types a type filter hides ([`Self::set_hidden_kinds`]); kept beside
    /// [`SessionFilter`] so the filter's literal shape stays what its callers build.
    hidden_kinds: Vec<SessionMessageKind>,
    matcher: Option<Regex>,
    /// The matching sequence numbers from `filtered_head` on.
    filtered: Vec<usize>,
    filtered_head: usize,
}

impl SessionStore {
    /// An empty store that masks `secrets` in every event it is given, within the
    /// default [`SessionBudget`].
    pub fn new(secrets: SecretValues) -> Self {
        Self::with_budget(secrets, SessionBudget::default())
    }

    /// [`Self::new`] within `budget`.
    pub fn with_budget(secrets: SecretValues, budget: SessionBudget) -> Self {
        Self {
            secrets,
            budget,
            events: Vec::new(),
            events_head: 0,
            spill_files: VecDeque::new(),
            dropped_spill_files: Vec::new(),
            inline_bytes: 0,
            held_bytes: 0,
            dropped: 0,
            generation: 0,
            filter: SessionFilter::default(),
            hidden_kinds: Vec::new(),
            matcher: None,
            filtered: Vec::new(),
            filtered_head: 0,
        }
    }

    /// Store `event`, redacted, spilling a payload over [`SPILL_THRESHOLD`]. Runs on a
    /// tokio runtime (see the module docs). A failed spill stores nothing.
    pub async fn push(&mut self, event: SessionEvent) -> io::Result<()> {
        let prepared = Self::prepare(event, &self.secrets).await?;
        self.push_prepared(prepared);
        Ok(())
    }

    /// The values this store masks, for a [`Self::prepare`] run away from the store.
    pub fn secrets(&self) -> SecretValues {
        self.secrets.clone()
    }

    /// The first half of [`Self::push`], without the store: `event` redacted with
    /// `secrets` and, over [`SPILL_THRESHOLD`], spilled. Runs on a tokio runtime. A host
    /// that keeps the store in an entity cannot hold it across this await, so it runs this
    /// apart and hands the result to [`Self::push_prepared`].
    pub async fn prepare(event: SessionEvent, secrets: &SecretValues) -> io::Result<PreparedEvent> {
        let mut spill_file = None;
        let event = match event.redacted(secrets) {
            SessionEvent::Sent(message) => {
                SessionEvent::Sent(spill(message, &mut spill_file).await?)
            }
            SessionEvent::Received(message) => {
                SessionEvent::Received(spill(message, &mut spill_file).await?)
            }
            other => other,
        };
        Ok(PreparedEvent { event, spill_file })
    }

    /// Forget every held event and keep only `error`: a connection attempt that failed
    /// before any event, so the log reads that failure rather than the previous
    /// session's rows. An error carries no payload to spill, so this needs no runtime.
    /// The forgotten events go back to the caller to drop off the foreground.
    pub fn restart_with_error(&mut self, error: SessionError) -> ClearedSession {
        let cleared = self.clear();
        let event = SessionEvent::Error(error).redacted(&self.secrets);
        self.push_prepared(PreparedEvent {
            event,
            spill_file: None,
        });
        cleared
    }

    /// The second half of [`Self::push`]: store a [`Self::prepare`]d event, index it for
    /// the filter and take over its spill file. Past the budget, the oldest events are
    /// dropped (see the module docs).
    pub fn push_prepared(&mut self, prepared: PreparedEvent) {
        let PreparedEvent { event, spill_file } = prepared;
        let seq = self.end_seq();
        self.spill_files
            .extend(spill_file.map(|spill_file| (seq, spill_file)));
        self.inline_bytes += payload_len(&event);
        self.held_bytes += held_bytes_of(&event);
        if self.matches(&event) {
            self.filtered.push(seq);
        }
        self.events.push(event);
        self.enforce_budget();
    }

    /// Every held event, in the order it happened. The first is sequence number
    /// [`Self::dropped`].
    pub fn events(&self) -> &[SessionEvent] {
        self.events.get(self.events_head..).unwrap_or_default()
    }

    /// The temp file behind event `seq`'s spilled payload. A reader that holds the
    /// handle keeps the file on disk across a [`Self::clear`] until it is done.
    pub(crate) fn spill_file(&self, seq: usize) -> Option<SpilledFile> {
        self.spill_files
            .iter()
            .find(|(file_seq, _)| *file_seq == seq)
            .map(|(_, file)| file.clone())
    }

    /// The held event with sequence number `seq`; `None` once it was dropped.
    pub fn event(&self, seq: usize) -> Option<&SessionEvent> {
        self.events().get(seq.checked_sub(self.dropped)?)
    }

    /// The sequence number the next event gets.
    pub fn end_seq(&self) -> usize {
        self.dropped + self.len()
    }

    /// How many of the oldest events were dropped to stay within the budget since the
    /// last clear.
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Changes on every [`Self::clear`], which restarts the numbering.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn len(&self) -> usize {
        self.events.len().saturating_sub(self.events_head)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The payload bytes held in memory: whole inline payloads plus spilled previews.
    pub fn inline_bytes(&self) -> usize {
        self.inline_bytes
    }

    /// Every byte the held events own in memory, which the budget caps: payloads plus
    /// protocol fields and lifecycle text (see the module docs).
    pub fn held_bytes(&self) -> usize {
        self.held_bytes
    }

    /// The spill files of the events dropped since the last call. Dropping them deletes
    /// the files: file IO, so a host drops them on a background task.
    pub fn take_dropped_spill_files(&mut self) -> Vec<SpilledFile> {
        std::mem::take(&mut self.dropped_spill_files)
    }

    /// Drop the oldest events until the store is within its budget, keeping the newest
    /// event whatever its size.
    fn enforce_budget(&mut self) {
        while self.len() > 1
            && (self.len() > self.budget.max_events || self.held_bytes > self.budget.max_bytes)
        {
            self.drop_oldest();
        }
        compact_front(&mut self.events, &mut self.events_head);
        compact_front(&mut self.filtered, &mut self.filtered_head);
    }

    fn drop_oldest(&mut self) {
        let Some(slot) = self.events.get_mut(self.events_head) else {
            return;
        };
        // A unit-like variant owns nothing on the heap, so emptying the slot frees the
        // event now; the slot itself is reclaimed by `compact_front`.
        let event = std::mem::replace(
            slot,
            SessionEvent::Closed {
                reason: CloseReason::Client,
            },
        );
        self.inline_bytes = self.inline_bytes.saturating_sub(payload_len(&event));
        self.held_bytes = self.held_bytes.saturating_sub(held_bytes_of(&event));
        let seq = self.dropped;
        self.events_head += 1;
        self.dropped += 1;
        if self.filtered.get(self.filtered_head) == Some(&seq) {
            self.filtered_head += 1;
        }
        while self
            .spill_files
            .front()
            .is_some_and(|(spilled_seq, _)| *spilled_seq <= seq)
        {
            if let Some((_, file)) = self.spill_files.pop_front() {
                self.dropped_spill_files.push(file);
            }
        }
    }

    /// Apply `filter` and compute its matching rows once; later pushes extend them.
    pub fn set_filter(&mut self, filter: SessionFilter) -> Result<(), regex::Error> {
        self.matcher = if filter.text.is_empty() {
            None
        } else {
            Some(
                RegexBuilder::new(&regex::escape(&filter.text))
                    .case_insensitive(true)
                    .build()?,
            )
        };
        self.filter = filter;
        self.refilter();
        Ok(())
    }

    /// Hide every event of the `kinds` from the matching rows, on top of the filter. A
    /// hidden [`SessionMessageKind::Event`] hides the lifecycle events too (connecting,
    /// connected, errors, closes): they are the log's events.
    pub fn set_hidden_kinds(&mut self, kinds: Vec<SessionMessageKind>) {
        self.hidden_kinds = kinds;
        self.refilter();
    }

    /// The message types [`Self::set_hidden_kinds`] hides.
    pub fn hidden_kinds(&self) -> &[SessionMessageKind] {
        &self.hidden_kinds
    }

    fn refilter(&mut self) {
        let first = self.dropped;
        self.filtered = self
            .events()
            .iter()
            .enumerate()
            .filter(|(_, event)| self.matches(event))
            .map(|(index, _)| first + index)
            .collect();
        self.filtered_head = 0;
    }

    /// The sequence numbers of the held events the current filter matches, in order.
    pub fn filtered(&self) -> &[usize] {
        self.filtered.get(self.filtered_head..).unwrap_or_default()
    }

    /// Forget every event and restart the numbering. The events and their spill files
    /// (dropped ones not taken yet too) are handed back: dropping them frees the payloads
    /// and deletes the files, so a view drops them on a background task (deleting is
    /// file IO).
    pub fn clear(&mut self) -> ClearedSession {
        self.filtered.clear();
        self.filtered_head = 0;
        self.inline_bytes = 0;
        self.held_bytes = 0;
        self.dropped = 0;
        self.generation = self.generation.wrapping_add(1);
        let mut spill_files = std::mem::take(&mut self.dropped_spill_files);
        spill_files.extend(self.spill_files.drain(..).map(|(_, file)| file));
        self.events_head = 0;
        ClearedSession {
            _events: std::mem::take(&mut self.events),
            _spill_files: spill_files,
        }
    }

    /// The session as it is now, for an export off the foreground. The snapshot shares
    /// the spill files, so a [`Self::clear`] while it is written deletes nothing it reads.
    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            events: self.events().to_vec(),
            dropped: self.dropped,
            _spill_files: self
                .spill_files
                .iter()
                .map(|(_, file)| file.clone())
                .collect(),
        }
    }

    /// Write the held events as JSON lines, copying spilled payloads from their files in
    /// chunks. Blocking IO: run it on a background task.
    pub fn export_jsonl(&self, writer: &mut impl Write) -> io::Result<()> {
        export_events(self.events(), writer)
    }

    fn matches(&self, event: &SessionEvent) -> bool {
        let message = event.message();
        let kind = message.map_or(SessionMessageKind::Event, |message| message.kind);
        if self.hidden_kinds.contains(&kind) {
            return false;
        }
        if let Some(direction) = self.filter.direction {
            let event_direction = match event {
                SessionEvent::Sent(_) => Some(SessionDirection::Sent),
                SessionEvent::Received(_) => Some(SessionDirection::Received),
                _ => None,
            };
            if event_direction != Some(direction) {
                return false;
            }
        }
        if let Some(kind) = self.filter.kind
            && message.map(|message| message.kind) != Some(kind)
        {
            return false;
        }
        self.matcher.as_ref().is_none_or(|matcher| {
            searchable_text(event)
                .into_iter()
                .any(|bytes| matcher.is_match(bytes))
        })
    }
}

/// An event [`SessionStore::prepare`] made ready for [`SessionStore::push_prepared`]:
/// redacted, and its payload spilled when it was over [`SPILL_THRESHOLD`].
pub struct PreparedEvent {
    event: SessionEvent,
    /// The spilled payload's temp file, which the store takes over.
    spill_file: Option<SpilledFile>,
}

/// `message` with a payload over the threshold moved to a temp file, whose owner lands
/// in `spill_file`.
async fn spill(message: Message, spill_file: &mut Option<SpilledFile>) -> io::Result<Message> {
    let bytes = match &message.payload {
        Payload::Inline(bytes) if bytes.len() > SPILL_THRESHOLD => bytes,
        _ => return Ok(message),
    };
    let mut writer = SpillWriter::new(PREVIEW_LEN);
    writer.push(bytes).await?;
    let payload = match writer.into_body().await? {
        ResponseBody::Spilled {
            prefix,
            file,
            total_len,
        } => {
            let payload = Payload::Spilled {
                path: file.path().to_path_buf(),
                len: total_len,
                prefix,
            };
            *spill_file = Some(file);
            payload
        }
        ResponseBody::Bytes(bytes) => Payload::Inline(bytes),
        ResponseBody::File { .. } | ResponseBody::EventStream(_) => {
            return Err(io::Error::other(
                "The message payload could not be moved to a temp file",
            ));
        }
    };
    Ok(Message { payload, ..message })
}

/// What [`SessionStore::clear`] took out of the store; dropping it frees the payloads
/// and deletes the spill files.
pub struct ClearedSession {
    _events: Vec<SessionEvent>,
    _spill_files: Vec<SpilledFile>,
}

/// A copy of a session's events that keeps their spill files alive
/// ([`SessionStore::snapshot`]); `Send`, so a background task can export it.
pub struct SessionSnapshot {
    events: Vec<SessionEvent>,
    dropped: usize,
    _spill_files: Vec<SpilledFile>,
}

impl SessionSnapshot {
    /// How many older events the store had dropped when the snapshot was taken; the
    /// export holds only the rest.
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// [`SessionStore::export_jsonl`] for the snapshot. Blocking IO: run it on a
    /// background task.
    pub fn export_jsonl(&self, writer: &mut impl Write) -> io::Result<()> {
        export_events(&self.events, writer)
    }
}

/// One [`to_jsonl_line`] per event, a spilled payload copied from its file in chunks.
fn export_events(events: &[SessionEvent], writer: &mut impl Write) -> io::Result<()> {
    for event in events {
        match event
            .message()
            .map(|message| (message.kind, &message.payload))
        {
            Some((kind, Payload::Spilled { path, prefix, .. })) => {
                write_spilled_line(writer, event, kind, prefix, path)?;
            }
            _ => writer.write_all(to_jsonl_line(event).as_bytes())?,
        }
        writer.write_all(b"\n")?;
    }
    writer.flush()
}

/// Reclaim the emptied slots before `head` once they are half of `items`: each held item
/// moves at most once per as many drops, so dropping stays amortized O(1).
fn compact_front<T>(items: &mut Vec<T>, head: &mut usize) {
    if *head > 0 && *head * 2 >= items.len() {
        items.drain(..*head);
        *head = 0;
    }
}

/// The payload bytes `event` holds in memory: [`SessionStore::inline_bytes`]'s share.
fn payload_len(event: &SessionEvent) -> usize {
    event
        .message()
        .map_or(0, |message| message.payload.bytes().len())
}

/// Every byte `event` owns in memory that a sender controls: the budget's share.
fn held_bytes_of(event: &SessionEvent) -> usize {
    let headers = |headers: &[(String, String)]| -> usize {
        headers
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum()
    };
    match event {
        SessionEvent::Connecting { target } => target.len(),
        SessionEvent::Connected { details } => {
            headers(&details.request_headers)
                + headers(&details.response_headers)
                + details.protocol.as_ref().map_or(0, String::len)
        }
        SessionEvent::Sent(message) | SessionEvent::Received(message) => {
            let path = match &message.payload {
                Payload::Spilled { path, .. } => path.as_os_str().len(),
                Payload::Inline(_) => 0,
            };
            let fields = match &message.fields {
                ProtocolFields::SocketIo { event, .. } => event.len(),
                ProtocolFields::Sse { event, id, .. } => {
                    event.as_ref().map_or(0, String::len) + id.as_ref().map_or(0, String::len)
                }
                ProtocolFields::None
                | ProtocolFields::Grpc { .. }
                | ProtocolFields::WebSocket { .. } => 0,
            };
            message.payload.bytes().len() + path + fields
        }
        SessionEvent::Error(error) => error.message.len(),
        SessionEvent::Closed { reason } => match reason {
            CloseReason::Server { reason, .. } => reason.len(),
            CloseReason::Client | CloseReason::Lost | CloseReason::Refused { .. } => 0,
        },
    }
}

/// The in-memory text the filter's search looks at.
fn searchable_text(event: &SessionEvent) -> Vec<&[u8]> {
    match event {
        SessionEvent::Connecting { target } => vec![target.as_bytes()],
        SessionEvent::Connected { details } => details
            .protocol
            .iter()
            .map(|protocol| protocol.as_bytes())
            .collect(),
        SessionEvent::Sent(message) | SessionEvent::Received(message) => {
            let mut text = vec![message.payload.bytes()];
            match &message.fields {
                ProtocolFields::SocketIo { event, .. } => text.push(event.as_bytes()),
                ProtocolFields::Sse { event, id, .. } => {
                    text.extend(event.iter().chain(id.iter()).map(|name| name.as_bytes()));
                }
                ProtocolFields::None
                | ProtocolFields::Grpc { .. }
                | ProtocolFields::WebSocket { .. } => {}
            }
            text
        }
        SessionEvent::Error(error) => vec![error.message.as_bytes()],
        SessionEvent::Closed { reason } => match reason {
            api_model::CloseReason::Server { reason, .. } => vec![reason.as_bytes()],
            api_model::CloseReason::Client
            | api_model::CloseReason::Lost
            | api_model::CloseReason::Refused { .. } => Vec::new(),
        },
    }
}

/// One spilled message's line: [`to_jsonl_line`]'s own line with the payload `data`
/// replaced by the whole payload, streamed from the preview and the spill file.
fn write_spilled_line(
    writer: &mut impl Write,
    event: &SessionEvent,
    kind: SessionMessageKind,
    prefix: &[u8],
    path: &Path,
) -> io::Result<()> {
    let base64 = kind == SessionMessageKind::Binary || !is_utf8(prefix, path)?;
    let mut line: Value = serde_json::from_str(&to_jsonl_line(event))?;
    let payload = line
        .pointer_mut("/message/payload")
        .and_then(Value::as_object_mut)
        .filter(|payload| payload.contains_key("data"))
        .ok_or_else(|| io::Error::other("A session message line has no payload data"))?;
    payload.insert(
        "encoding".to_owned(),
        Value::from(if base64 { "base64" } else { "utf8" }),
    );
    payload.shift_remove("spilled");
    payload.shift_remove("len");

    let data = StreamedPayload {
        prefix,
        path,
        base64,
        error: Cell::new(None),
    };
    let written = serde_json::to_writer(
        &mut *writer,
        &Patched {
            value: &line,
            path: &["message", "payload", "data"],
            leaf: &data,
        },
    );
    if let Some(error) = data.error.take() {
        return Err(error);
    }
    Ok(written?)
}

/// Whether the whole spilled payload is valid UTF-8, read in chunks.
fn is_utf8(prefix: &[u8], path: &Path) -> io::Result<bool> {
    let mut carry = Utf8Carry::default();
    let checked = for_each_chunk(prefix, path, |chunk| carry.feed(chunk, |_| Ok(())))
        .and_then(|()| carry.finish());
    match checked {
        Ok(()) => Ok(true),
        Err(StreamError::NotUtf8) => Ok(false),
        Err(StreamError::Io(error)) => Err(error),
        Err(StreamError::Write) => Err(io::Error::other("Checking a spilled payload failed")),
    }
}

/// Why streaming a spilled payload stopped.
enum StreamError {
    Io(io::Error),
    /// The JSON writer refused the text; `serde_json` keeps the real error itself.
    Write,
    NotUtf8,
}

impl From<io::Error> for StreamError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<fmt::Error> for StreamError {
    fn from(_: fmt::Error) -> Self {
        Self::Write
    }
}

/// Call `each` with the preview, then with the spill file's bytes one chunk at a time.
fn for_each_chunk(
    prefix: &[u8],
    path: &Path,
    mut each: impl FnMut(&[u8]) -> Result<(), StreamError>,
) -> Result<(), StreamError> {
    each(prefix)?;
    let mut file = File::open(path)?;
    let mut buffer = vec![0; READ_CHUNK];
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        each(buffer.get(..read).unwrap_or_default())?;
    }
}

/// UTF-8 decoding across chunk boundaries: a character cut by a chunk end waits for the
/// rest of its bytes in the next chunk.
#[derive(Default)]
struct Utf8Carry {
    pending: Vec<u8>,
}

impl Utf8Carry {
    fn feed(
        &mut self,
        chunk: &[u8],
        mut text: impl FnMut(&str) -> Result<(), StreamError>,
    ) -> Result<(), StreamError> {
        self.pending.extend_from_slice(chunk);
        let complete = match std::str::from_utf8(&self.pending) {
            Ok(_) => self.pending.len(),
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => return Err(StreamError::NotUtf8),
        };
        let valid = self
            .pending
            .get(..complete)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .ok_or(StreamError::NotUtf8)?;
        text(valid)?;
        self.pending.drain(..complete);
        Ok(())
    }

    fn finish(&self) -> Result<(), StreamError> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(StreamError::NotUtf8)
        }
    }
}

/// The JSON string of a spilled payload, written chunk by chunk: `serde_json` escapes
/// each piece `collect_str` hands it, so the payload is never one string in memory.
struct StreamedPayload<'a> {
    prefix: &'a [u8],
    path: &'a Path,
    base64: bool,
    /// The IO error that stopped the stream; `fmt` can only report that it stopped.
    error: Cell<Option<io::Error>>,
}

impl StreamedPayload<'_> {
    fn write_text(&self, f: &mut fmt::Formatter<'_>) -> Result<(), StreamError> {
        let mut carry = Utf8Carry::default();
        for_each_chunk(self.prefix, self.path, |chunk| {
            carry.feed(chunk, |text| Ok(f.write_str(text)?))
        })?;
        carry.finish()
    }

    fn write_base64(&self, f: &mut fmt::Formatter<'_>) -> Result<(), StreamError> {
        let engine = base64::engine::general_purpose::STANDARD;
        // Whole 3-byte groups encode without padding, so only the last group may pad.
        let mut pending: Vec<u8> = Vec::new();
        for_each_chunk(self.prefix, self.path, |chunk| {
            pending.extend_from_slice(chunk);
            let whole = pending.len() / 3 * 3;
            f.write_str(&engine.encode(pending.get(..whole).unwrap_or_default()))?;
            pending.drain(..whole);
            Ok(())
        })?;
        Ok(f.write_str(&engine.encode(&pending))?)
    }
}

impl fmt::Display for StreamedPayload<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let streamed = if self.base64 {
            self.write_base64(f)
        } else {
            self.write_text(f)
        };
        streamed.map_err(|error| {
            match error {
                StreamError::Io(error) => self.error.set(Some(error)),
                StreamError::NotUtf8 => self.error.set(Some(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "A spilled payload changed while it was exported",
                ))),
                StreamError::Write => {}
            }
            fmt::Error
        })
    }
}

impl Serialize for StreamedPayload<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// `value` serialized as it is, except the entry at `path`, which is `leaf`.
struct Patched<'a, T> {
    value: &'a Value,
    path: &'a [&'a str],
    leaf: &'a T,
}

impl<T: Serialize> Serialize for Patched<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some((key, rest)) = self.path.split_first() else {
            return self.leaf.serialize(serializer);
        };
        let Value::Object(object) = self.value else {
            return self.value.serialize(serializer);
        };
        let mut map = serializer.serialize_map(Some(object.len()))?;
        for (name, value) in object {
            if name == key {
                map.serialize_entry(
                    name,
                    &Patched {
                        value,
                        path: rest,
                        leaf: self.leaf,
                    },
                )?;
            } else {
                map.serialize_entry(name, value)?;
            }
        }
        map.end()
    }
}

#[cfg(test)]
#[path = "session_store_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "session_store_budget_tests.rs"]
mod session_store_budget_tests;

#[cfg(test)]
#[path = "session_store_boundary_tests.rs"]
mod boundary_tests;
