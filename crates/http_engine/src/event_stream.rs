//! A `text/event-stream` response (REQ-SSE-01) read as it arrives: its events reach the
//! caller as [`SessionEvent`]s, one at a time, until the server closes the stream or the
//! user stops it.
//!
//! The transport hands the response body to [`EventStream::open`], which returns the
//! receiver the response carries ([`crate::ResponseBody::EventStream`]) and the pump that
//! feeds it. The pump owns the body: when it returns, the body is dropped, which closes
//! the connection. It returns when the server ends the body, when the body fails, when
//! [`EventStream::stop`] is called, and when every clone of the [`EventStream`] is gone —
//! so dropping the stream cancels it, as dropping a task does.
//!
//! The parser's size bounds drop or ignore oversized server input; every time they do,
//! the user is told through a [`SessionEvent::Error`] rather than the loss being silent.
//!
//! When the request's [`ReconnectPolicy`] is on ([`EventStream::open_reconnecting`]), a
//! dropped stream is reopened after the server's `retry` delay, sending `Last-Event-ID`
//! (REQ-SSE-03); each drop is reported as a [`SessionEvent::Error`], and stopping the
//! stream also stops the reconnects. When it is off, the first drop closes the stream.
//!
//! Memory is bounded twice over: at most [`EVENT_BUFFER`] events wait for the reader, and
//! the pump stops reading the body while the waiting events' payloads pass
//! [`MAX_QUEUED_BYTES`]. A server faster than the reader then waits in the socket
//! buffers, not in this process.
//!
//! Beside the parsed events, the stream keeps the bytes exactly as they arrived — comment
//! lines, CRs and all — in a ring of at most [`RAW_BUFFER_BYTES`] for the Raw view
//! ([`EventStream::raw`]). Older bytes fall off its front, and the snapshot says how many,
//! so the view can say its text is not the whole stream.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::task::Poll;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use api_model::{CloseReason, SessionError, SessionEvent};
use futures::channel::{mpsc, oneshot};
use futures::future::{self, Either};
use futures::task::AtomicWaker;
use futures::{SinkExt, Stream, StreamExt};

use crate::event_source::{
    EventSourceParser, MAX_EVENT_BYTES, MAX_FIELD_BYTES, MAX_ID_BYTES, ReconnectPolicy, SseEvent,
    read_with_reconnect_observed,
};
use crate::response::ResponseBody;

/// How many events wait for the reader before the pump stops reading the body.
const EVENT_BUFFER: usize = 64;

/// How many payload bytes may wait for the reader before the pump stops reading the body.
/// One event is always let through when nothing waits, so the most held is this plus one
/// event of up to [`MAX_EVENT_BYTES`] — about 20 MiB, never `EVENT_BUFFER` × 16 MiB.
pub const MAX_QUEUED_BYTES: usize = 4 * 1024 * 1024;

/// The most received bytes the raw ring keeps; older ones are dropped from its front.
pub const RAW_BUFFER_BYTES: usize = 1024 * 1024;

/// The stream's received bytes as the Raw view shows them: the newest at most
/// [`RAW_BUFFER_BYTES`], exactly as they arrived, and how many came before them and were
/// dropped.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RawSnapshot {
    pub bytes: Vec<u8>,
    pub dropped: u64,
}

impl RawSnapshot {
    /// Whether older bytes fell off the ring: the text is not the whole stream.
    pub fn is_truncated(&self) -> bool {
        self.dropped > 0
    }
}

// Bytes are server payloads, never logged: Debug says only how many.
impl fmt::Debug for RawSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawSnapshot")
            .field("len", &self.bytes.len())
            .field("dropped", &self.dropped)
            .finish()
    }
}

/// The bounded ring of received bytes, and who to tell when it grows.
#[derive(Default)]
struct RawRing {
    bytes: VecDeque<u8>,
    dropped: u64,
    /// One slot each: a full slot already says "changed", so a burst wakes a reader once.
    /// Cleared when the pump ends, which ends every listener's stream.
    listeners: Vec<mpsc::Sender<()>>,
    /// The pump is gone: nothing more arrives, and a new listener ends at once.
    ended: bool,
}

impl RawRing {
    fn append(&mut self, chunk: &[u8]) {
        self.bytes.extend(chunk);
        let over = self.bytes.len().saturating_sub(RAW_BUFFER_BYTES);
        if over > 0 {
            self.bytes.drain(..over);
            self.dropped = self
                .dropped
                .saturating_add(u64::try_from(over).unwrap_or(u64::MAX));
        }
        self.listeners
            .retain_mut(|listener| match listener.try_send(()) {
                Ok(()) => true,
                Err(error) => error.is_full(),
            });
    }
}

/// Ends every raw listener when the pump goes, however it goes.
struct RawGuard(Arc<Mutex<RawRing>>);

impl Drop for RawGuard {
    fn drop(&mut self) {
        let mut ring = lock(&self.0);
        ring.ended = true;
        ring.listeners.clear();
    }
}

/// Whether a `Content-Type` value names an event stream: its media type, parameters and
/// case aside, is `text/event-stream`.
pub(crate) fn is_event_stream(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/event-stream"))
}

/// The receiving end of an event-stream response.
///
/// Clones share one stream: an event is read by whichever clone asks first, and a stop
/// from any clone stops it for all. Two `EventStream`s are equal when they are the same
/// stream.
#[derive(Clone)]
pub struct EventStream {
    shared: Arc<Shared>,
}

struct Shared {
    receiving: futures::lock::Mutex<Receiving>,
    /// Dropping the sender is the stop signal. `None` once the stream was stopped.
    stop: Mutex<Option<oneshot::Sender<()>>>,
    /// The payload bytes waiting for the reader, shared with the pump.
    queue: Arc<QueueBudget>,
    /// The received bytes, shared with the pump.
    raw: Arc<Mutex<RawRing>>,
}

impl Shared {
    fn stop(&self) {
        drop(lock(&self.stop).take());
    }

    /// Neither stopped nor ended: the pump still holds the connection.
    fn is_open(&self) -> bool {
        lock(&self.stop)
            .as_ref()
            .is_some_and(|stop| !stop.is_canceled())
    }
}

/// The payload bytes queued between the pump and the reader, and the pump's wake-up for
/// when the reader takes some.
#[derive(Default)]
struct QueueBudget {
    queued: AtomicUsize,
    reader_took: AtomicWaker,
}

impl QueueBudget {
    /// Wait until `len` more bytes fit under [`MAX_QUEUED_BYTES`] — or nothing is queued,
    /// so an event bigger than the budget still passes — then count them.
    async fn reserve(&self, len: usize) {
        future::poll_fn(|cx| {
            // Registered before the check, so a release between the two still wakes us.
            self.reader_took.register(cx.waker());
            let queued = self.queued.load(Ordering::Acquire);
            if queued == 0 || queued.saturating_add(len) <= MAX_QUEUED_BYTES {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        self.queued.fetch_add(len, Ordering::AcqRel);
    }

    fn release(&self, len: usize) {
        // Only bytes `reserve` counted are released, so this never wraps.
        self.queued.fetch_sub(len, Ordering::AcqRel);
        self.reader_took.wake();
    }
}

/// The payload bytes an event holds while it waits in the queue.
fn queued_len(event: &SessionEvent) -> usize {
    match event {
        SessionEvent::Sent(message) | SessionEvent::Received(message) => {
            message.payload.bytes().len()
        }
        _ => 0,
    }
}

struct Receiving {
    events: mpsc::Receiver<SessionEvent>,
    /// A [`SessionEvent::Closed`] was handed out: the stream has nothing more to say.
    closed: bool,
}

impl EventStream {
    /// The receiver for `body`, a response body's chunks, and the pump that parses them
    /// into it. The caller runs the pump on the runtime the body belongs to; it ends on
    /// its own (module docs). `describe` turns a body failure into the sentence the user
    /// reads.
    pub(crate) fn open<S, B, E, D>(
        body: S,
        describe: D,
    ) -> (Self, impl Future<Output = ()> + Send + 'static)
    where
        S: Stream<Item = Result<B, E>> + Send + 'static,
        B: AsRef<[u8]> + Send + 'static,
        E: Send + 'static,
        D: Fn(E) -> String + Send + 'static,
    {
        let (stream, parts) = Self::new_parts();
        let PumpParts {
            sender,
            stop,
            queue,
            raw,
        } = parts;
        (stream, pump(body, sender, stop, queue, raw, describe))
    }

    /// Like [`EventStream::open`], but the pump reconnects after a drop while `policy`
    /// allows it (REQ-SSE-03). `connect` opens one connection, given the last event ID to
    /// send as `Last-Event-ID` (empty for none); its first call returns the response
    /// already received. An `Err` is the sentence the user reads. `sleep` waits out the
    /// reconnection time on the pump's runtime. Stopping the stream drops the pump, and
    /// with it any pending wait or connection, so nothing reconnects after a stop.
    pub(crate) fn open_reconnecting<C, CF, S, B, E, D, W, WF>(
        policy: ReconnectPolicy,
        mut connect: C,
        sleep: W,
        describe: D,
    ) -> (Self, impl Future<Output = ()> + Send + 'static)
    where
        C: FnMut(String) -> CF + Send + 'static,
        CF: Future<Output = Result<S, String>> + Send + 'static,
        S: Stream<Item = Result<B, E>> + Send + 'static,
        B: AsRef<[u8]> + Send + 'static,
        E: Send + 'static,
        D: Fn(E) -> String + Send + Sync + 'static,
        W: FnMut(Duration) -> WF + Send + 'static,
        WF: Future<Output = ()> + Send + 'static,
    {
        let (stream, parts) = Self::new_parts();
        let PumpParts {
            sender,
            stop,
            queue,
            raw,
        } = parts;
        let outbox = Arc::new(Mutex::new(Outbox::default()));
        let describe = Arc::new(describe);
        let raw = Arc::new(raw);
        let delivery = Delivery {
            sender,
            queue,
            outbox: Arc::clone(&outbox),
        };
        let mut delivery = delivery;
        let pump = async move {
            let connect = {
                let delivery = delivery.clone();
                let raw = Arc::clone(&raw);
                move |last_event_id: &str| {
                    let opening = connect(last_event_id.to_owned());
                    let mut delivery = delivery.clone();
                    let raw = Arc::clone(&raw);
                    let describe = Arc::clone(&describe);
                    async move {
                        if !delivery.flush().await {
                            return None;
                        }
                        match opening.await {
                            Ok(body) => Some(connection(body, delivery, raw, describe)),
                            Err(message) => {
                                lock(&delivery.outbox).fail(message);
                                None
                            }
                        }
                    }
                }
            };
            let on_event = {
                let outbox = Arc::clone(&outbox);
                move |event: SseEvent| {
                    lock(&outbox)
                        .events
                        .push(SessionEvent::Received(event.into_message(now_millis())));
                }
            };
            let on_parsed = {
                let outbox = Arc::clone(&outbox);
                move |parser: &EventSourceParser| {
                    let mut outbox = lock(&outbox);
                    let losses = outbox.dropped.update(parser);
                    outbox.events.extend(losses);
                }
            };
            let reading = read_with_reconnect_observed(policy, connect, sleep, on_event, on_parsed);
            // Stopped, or every `EventStream` is gone: the stream itself reports the
            // close. Dropping `reading` drops any pending wait and connection.
            if let Either::Right(((), _stop)) = future::select(stop, std::pin::pin!(reading)).await
            {
                if !delivery.flush().await {
                    return;
                }
                let lost = lock(&outbox).lost;
                let closed = SessionEvent::Closed {
                    reason: if lost {
                        CloseReason::Lost
                    } else {
                        CloseReason::Server {
                            code: None,
                            reason: String::new(),
                        }
                    },
                };
                // Nobody left to tell is the same end as a delivered close.
                if !delivery.send(closed).await {
                    return;
                }
            }
            drop(raw);
        };
        (stream, pump)
    }

    /// A new stream and the pieces its pump holds.
    fn new_parts() -> (Self, PumpParts) {
        let (sender, events) = mpsc::channel(EVENT_BUFFER);
        let (stop_sender, stop) = oneshot::channel();
        let queue = Arc::new(QueueBudget::default());
        let raw = Arc::new(Mutex::new(RawRing::default()));
        let stream = Self {
            shared: Arc::new(Shared {
                receiving: futures::lock::Mutex::new(Receiving {
                    events,
                    closed: false,
                }),
                stop: Mutex::new(Some(stop_sender)),
                queue: Arc::clone(&queue),
                raw: Arc::clone(&raw),
            }),
        };
        // Built here, not in the pump, so the listeners end even if the pump is dropped
        // before its first poll.
        let raw = RawGuard(raw);
        (
            stream,
            PumpParts {
                sender,
                stop,
                queue,
                raw,
            },
        )
    }

    /// The next event, waiting for it to arrive. The last event is always a
    /// [`SessionEvent::Closed`]; after it, `None`.
    pub async fn next(&self) -> Option<SessionEvent> {
        let mut receiving = self.shared.receiving.lock().await;
        if receiving.closed {
            return None;
        }
        let event = match receiving.events.next().await {
            Some(event) => {
                self.shared.queue.release(queued_len(&event));
                event
            }
            // The pump ended without saying why: it was stopped, or it went away.
            None => SessionEvent::Closed {
                reason: if self.is_stopped() {
                    CloseReason::Client
                } else {
                    CloseReason::Lost
                },
            },
        };
        if matches!(event, SessionEvent::Closed { .. }) {
            receiving.closed = true;
        }
        Some(event)
    }

    /// Stop the stream: the pump drops the body, which closes the connection. Events
    /// already received are still returned by [`EventStream::next`], then a
    /// [`SessionEvent::Closed`] with [`CloseReason::Client`]. Stopping twice does
    /// nothing more.
    pub fn stop(&self) {
        self.shared.stop();
    }

    /// Whether [`EventStream::stop`] was called.
    pub fn is_stopped(&self) -> bool {
        lock(&self.shared.stop).is_none()
    }

    /// Whether the connection is still open: not stopped, and the server has not ended
    /// the stream.
    pub fn is_open(&self) -> bool {
        self.shared.is_open()
    }

    /// The payload bytes received but not yet read, at most [`MAX_QUEUED_BYTES`] plus one
    /// event.
    pub fn queued_bytes(&self) -> usize {
        self.shared.queue.queued.load(Ordering::Acquire)
    }

    /// The bytes received so far, as the Raw view shows them (module docs).
    pub fn raw(&self) -> RawSnapshot {
        let ring = lock(&self.shared.raw);
        RawSnapshot {
            bytes: ring.bytes.iter().copied().collect(),
            dropped: ring.dropped,
        }
    }

    /// A signal per change of [`EventStream::raw`] — bursts coalesce into one — that ends
    /// when the stream does. Subscribed after the end, it ends at once.
    pub fn raw_changes(&self) -> mpsc::Receiver<()> {
        let (sender, receiver) = mpsc::channel(0);
        let mut ring = lock(&self.shared.raw);
        if !ring.ended {
            ring.listeners.push(sender);
        }
        receiver
    }
}

impl PartialEq for EventStream {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }
}

impl Eq for EventStream {}

// Events are server payloads, never logged: Debug says only whether it was stopped.
impl fmt::Debug for EventStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream")
            .field("stopped", &self.is_stopped())
            .finish_non_exhaustive()
    }
}

/// What a new stream's pump holds.
struct PumpParts {
    sender: mpsc::Sender<SessionEvent>,
    stop: oneshot::Receiver<()>,
    queue: Arc<QueueBudget>,
    raw: RawGuard,
}

/// What the reconnecting pump has to tell the reader, gathered between deliveries.
#[derive(Default)]
struct Outbox {
    events: Vec<SessionEvent>,
    dropped: Dropped,
    /// The last connection failed or broke, rather than the server ending it.
    lost: bool,
}

impl Outbox {
    fn fail(&mut self, message: String) {
        self.events
            .push(SessionEvent::Error(SessionError { message }));
        self.lost = true;
    }
}

/// The reconnecting pump's way to the reader: the outbox it drains and the bounded
/// channel it drains into.
#[derive(Clone)]
struct Delivery {
    sender: mpsc::Sender<SessionEvent>,
    queue: Arc<QueueBudget>,
    outbox: Arc<Mutex<Outbox>>,
}

impl Delivery {
    /// Hand `event` to the reader within the byte budget. False when nobody is left.
    async fn send(&mut self, event: SessionEvent) -> bool {
        self.queue.reserve(queued_len(&event)).await;
        self.sender.send(event).await.is_ok()
    }

    /// Hand everything in the outbox to the reader. False when nobody is left.
    async fn flush(&mut self) -> bool {
        let events = std::mem::take(&mut lock(&self.outbox).events);
        for event in events {
            if !self.send(event).await {
                return false;
            }
        }
        true
    }
}

/// One connection's body as the reconnect loop reads it: before each chunk the events
/// parsed from the last one are delivered, so the reader's backpressure reaches the
/// socket. A body failure ends the connection and is reported.
fn connection<S, B, E, D>(
    body: S,
    delivery: Delivery,
    raw: Arc<RawGuard>,
    describe: Arc<D>,
) -> impl Stream<Item = Vec<u8>>
where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
    D: Fn(E) -> String,
{
    futures::stream::unfold(
        (Box::pin(body), delivery),
        move |(mut body, mut delivery)| {
            let raw = Arc::clone(&raw);
            let describe = Arc::clone(&describe);
            async move {
                if !delivery.flush().await {
                    return None;
                }
                match body.next().await {
                    Some(Ok(bytes)) => {
                        lock(&raw.0).append(bytes.as_ref());
                        Some((bytes.as_ref().to_vec(), (body, delivery)))
                    }
                    Some(Err(error)) => {
                        lock(&delivery.outbox).fail(describe(error));
                        None
                    }
                    None => {
                        lock(&delivery.outbox).lost = false;
                        None
                    }
                }
            }
        },
    )
}

/// Read `body` into `sender` until it ends, fails or is stopped. Returning drops `body`,
/// which closes the connection.
async fn pump<S, B, E, D>(
    body: S,
    mut sender: mpsc::Sender<SessionEvent>,
    mut stop: oneshot::Receiver<()>,
    queue: Arc<QueueBudget>,
    raw: RawGuard,
    describe: D,
) where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
    D: Fn(E) -> String,
{
    let mut body = std::pin::pin!(body);
    let mut parser = EventSourceParser::new();
    let mut reported = Dropped::default();
    loop {
        let chunk = match future::select(&mut stop, body.next()).await {
            // Stopped, or every `EventStream` is gone: the stream itself reports the
            // close, since nobody may be left to receive it from here.
            Either::Left(_) => return,
            Either::Right((chunk, _)) => chunk,
        };
        let mut events: Vec<SessionEvent> = match chunk {
            Some(Ok(bytes)) => {
                lock(&raw.0).append(bytes.as_ref());
                parser
                    .feed(bytes.as_ref())
                    .into_iter()
                    .map(|event| SessionEvent::Received(event.into_message(now_millis())))
                    .collect()
            }
            Some(Err(error)) => {
                parser.finish();
                vec![
                    SessionEvent::Error(SessionError {
                        message: describe(error),
                    }),
                    SessionEvent::Closed {
                        reason: CloseReason::Lost,
                    },
                ]
            }
            None => {
                // An event without its closing blank line is never dispatched.
                parser.finish();
                vec![SessionEvent::Closed {
                    reason: CloseReason::Server {
                        code: None,
                        reason: String::new(),
                    },
                }]
            }
        };
        let ended = matches!(events.last(), Some(SessionEvent::Closed { .. }));
        // The loss is reported before the close, so the user reads it in the log.
        let losses = reported.update(&parser);
        let insert_at = if ended {
            events.len().saturating_sub(1)
        } else {
            events.len()
        };
        events.splice(insert_at..insert_at, losses);
        for event in events {
            let len = queued_len(&event);
            let send = async {
                queue.reserve(len).await;
                sender.send(event).await
            };
            let delivered = match future::select(&mut stop, std::pin::pin!(send)).await {
                Either::Left(_) => false,
                Either::Right((sent, _)) => sent.is_ok(),
            };
            if !delivered {
                return;
            }
        }
        if ended {
            return;
        }
    }
}

/// What the parser's bounds have dropped so far, and what the user was told of.
#[derive(Default)]
struct Dropped {
    events: u64,
    fields: u64,
}

impl Dropped {
    /// The errors that tell the user about what was dropped since the last call.
    fn update(&mut self, parser: &EventSourceParser) -> Vec<SessionEvent> {
        let mut errors = Vec::new();
        let events = parser.oversized_events_dropped();
        if events > self.events {
            let new = events - self.events;
            errors.push(SessionEvent::Error(SessionError {
                message: format!(
                    "{new} {} larger than {} MiB {} dropped. Send smaller events to see them.",
                    plural(new, "event", "events"),
                    MAX_EVENT_BYTES / (1024 * 1024),
                    plural(new, "was", "were"),
                ),
            }));
            self.events = events;
        }
        let fields = parser.oversized_fields_ignored();
        if fields > self.fields {
            let new = fields - self.fields;
            errors.push(SessionEvent::Error(SessionError {
                message: format!(
                    "{new} oversized `id` or `event` {} ignored (limits: {} KiB for `id`, \
                     {} KiB for `event`).",
                    plural(new, "field was", "fields were"),
                    MAX_ID_BYTES / 1024,
                    MAX_FIELD_BYTES / 1024,
                ),
            }));
            self.fields = fields;
        }
        errors
    }
}

fn plural(count: u64, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

/// Now, in milliseconds since the Unix epoch, as [`api_model::Message::at`] counts. A
/// clock before the epoch reads as the epoch.
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

/// The stop signal's lock. A poisoned lock still holds usable state.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The event stream a send left open, held where a cancel can reach it: the
/// [`crate::HttpClient`] stops it when its owner cancels or sends again (REQ-HTTP-12).
/// It holds the stream weakly — it can stop the stream, never keep it alive: once the
/// response that carries it is dropped, the stream stops and its connection closes.
#[derive(Clone, Default)]
pub(crate) struct OpenStream {
    state: Arc<Mutex<OpenStreamState>>,
}

#[derive(Default)]
struct OpenStreamState {
    stream: Option<Weak<Shared>>,
    /// Cancelled before the send handed its stream over: one arriving later is stopped
    /// on arrival, so a cancel racing the response never leaves a stream running.
    cancelled: bool,
}

impl OpenStream {
    /// Keep `body`'s stream, when it is one, for a later [`OpenStream::stop`].
    pub(crate) fn hold(&self, body: &ResponseBody) {
        let ResponseBody::EventStream(stream) = body else {
            return;
        };
        let mut state = lock(&self.state);
        if state.cancelled {
            stream.stop();
        } else {
            state.stream = Some(Arc::downgrade(&stream.shared));
        }
    }

    /// Whether the held stream still has its connection open.
    pub(crate) fn is_open(&self) -> bool {
        lock(&self.state)
            .stream
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|shared| shared.is_open())
    }

    /// Stop the held stream, and any stream held from now on.
    pub(crate) fn stop(&self) {
        let mut state = lock(&self.state);
        state.cancelled = true;
        if let Some(shared) = state.stream.take().and_then(|stream| stream.upgrade()) {
            shared.stop();
        }
    }
}

#[cfg(test)]
#[path = "event_stream_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "event_stream_raw_tests.rs"]
mod event_stream_raw_tests;

#[cfg(test)]
#[path = "event_stream_reconnect_tests.rs"]
mod event_stream_reconnect_tests;

#[cfg(test)]
#[path = "event_stream_raw_boundary_tests.rs"]
mod event_stream_raw_boundary_tests;
