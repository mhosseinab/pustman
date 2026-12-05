//! Event-stream mode (REQ-SSE-01): an SSE response turns the Body pane into a live
//! Message log under a "Streaming…" status line with a Stop control; Stop closes the
//! connection and the status line says why the stream ended; 10,000 events render only
//! the rows on screen.
//!
//! The responses cross a real loopback socket through `ReqwestTransport` (the
//! `http_engine/tests/event_stream_lifecycle.rs` shape): `http_engine` builds an
//! `EventStream` only from a live body. The scripted server runs on a plain thread, and
//! every wait is bounded, so a regression fails instead of hanging.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

use api_model::{CloseReason, Method, SessionEvent};
use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{
    RequestBody, ReqwestTransport, ResolvedRequest, Response, SendSettings, Transport as _,
};
use ui::test_support::{draw_window, init_test};

use super::{STOP_BUTTON_SELECTOR, STREAM_STATUS_SELECTOR, STREAMING_TEXT, StreamState};
use crate::session_log::SessionLog;
use crate::session_store::SessionStore;
use crate::{BODY_PANE_SELECTOR, EventStreamView, ResponseView};

/// Long enough for a loopback exchange on a loaded machine.
const WAIT: Duration = Duration::from_secs(20);

const SSE_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
    cache-control: no-cache\r\nconnection: close\r\n\r\n";

/// What the scripted server does after writing its events.
enum Then {
    /// Keep the connection open until the client closes it, then report that.
    AwaitClientClose(mpsc::Sender<()>),
    /// Close the connection: the server ends the stream.
    Close,
}

/// Serve one SSE response on `127.0.0.1`: the head, `events`, then `then`.
fn serve(events: Vec<u8>, then: Then) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    std::thread::spawn(move || {
        let (mut socket, _peer) = listener.accept().expect("one connection");
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = socket.read(&mut buffer).expect("the request head");
            assert!(read > 0, "the client closed before sending its request");
            request.extend_from_slice(&buffer[..read]);
        }
        if socket.write_all(SSE_HEAD).is_err() || socket.write_all(&events).is_err() {
            return;
        }
        if socket.flush().is_err() {
            return;
        }
        match then {
            Then::Close => {}
            Then::AwaitClientClose(closed) => {
                // A read of zero bytes (or a reset) is the client closing.
                loop {
                    match socket.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
                if closed.send(()).is_err() {
                    // The test already gave up waiting.
                }
            }
        }
    });
    format!("http://{address}/events")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

/// GET `url` over the real transport and return the response, its stream still open.
fn fetch(runtime: &tokio::runtime::Runtime, url: &str) -> Response {
    let transport = ReqwestTransport::new(runtime.handle().clone());
    let request = ResolvedRequest::new(
        Method::Get,
        url,
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a resolvable URL");
    runtime
        .block_on(transport.send(request))
        .expect("the send succeeds")
}

/// A response viewer showing `response`, with the app's tokio runtime set to `runtime`.
fn open_viewer<'a>(
    runtime: &tokio::runtime::Runtime,
    response: Response,
    cx: &'a mut TestAppContext,
) -> (
    Entity<ResponseView>,
    Entity<EventStreamView>,
    &'a mut VisualTestContext,
) {
    // Events arrive from tokio's threads: the scheduler may park for them.
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
    });
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = ResponseView::new(cx);
        view.set_response(response, cx);
        view
    });
    let stream = cx
        .read(|cx| view.read(cx).event_stream().cloned())
        .expect("an event-stream response is shown as a live log");
    draw_window(cx);
    (view, stream, cx)
}

fn log_and_store(
    stream: &Entity<EventStreamView>,
    cx: &VisualTestContext,
) -> (Entity<SessionLog>, Entity<SessionStore>) {
    cx.read(|cx| {
        let log = stream.read(cx).log().clone();
        let store = log.read(cx).store().clone();
        (log, store)
    })
}

fn is_drawn(selector: String, cx: &mut VisualTestContext) -> bool {
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(selector).is_some()
}

fn row_is_drawn(log: &Entity<SessionLog>, seq: usize, cx: &mut VisualTestContext) -> bool {
    let id = cx.read(|cx| log.read(cx).row_element_id(seq));
    is_drawn(id.to_string(), cx)
}

fn status_reads(text: &str, cx: &mut VisualTestContext) -> bool {
    is_drawn(format!("{STREAM_STATUS_SELECTOR}-{text}"), cx)
}

#[gpui::test]
async fn sse_response_shows_live_log_rows(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (closed, _client_closed) = mpsc::channel();
    // The second event's oversized `id` is ignored by the parser, which says so as an
    // error event: the user reads that in the log too.
    let mut events = b"data: first\n\n".to_vec();
    events.extend_from_slice(format!("id: {}\ndata: second\n\n", "x".repeat(2048)).as_bytes());
    let url = serve(events, Then::AwaitClientClose(closed));
    let response = fetch(&runtime, &url);
    let (_view, stream, cx) = open_viewer(&runtime, response, cx);
    let (log, store) = log_and_store(&stream, cx);

    cx.condition(&store, |store, _| store.len() >= 3).await;
    draw_window(cx);

    assert!(
        is_drawn(BODY_PANE_SELECTOR.to_owned(), cx),
        "the live log takes the Body pane's place"
    );
    let (first, second, notice) = cx.read(|cx| {
        let log = log.read(cx);
        (
            log.summary(0, cx).map(|row| row.preview),
            log.summary(1, cx).map(|row| row.preview),
            log.summary(2, cx).map(|row| row.preview),
        )
    });
    assert_eq!(first.as_deref(), Some("first"));
    assert_eq!(second.as_deref(), Some("second"));
    let notice = notice.expect("the parser's notice is a row of the log");
    assert!(
        notice.contains("ignored"),
        "the dropped field is reported in the log, got {notice:?}"
    );
    for seq in 0..3 {
        assert!(row_is_drawn(&log, seq, cx), "row {seq} is on screen");
    }
    assert!(
        status_reads(STREAMING_TEXT, cx),
        "the status line reads \"Streaming…\" while the stream is open"
    );
    assert!(
        is_drawn(STOP_BUTTON_SELECTOR.to_owned(), cx),
        "an open stream offers Stop"
    );
    assert_eq!(
        cx.read(|cx| stream.read(cx).state().clone()),
        StreamState::Streaming
    );
}

#[gpui::test]
async fn stop_button_closes_stream_and_shows_reason(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (closed, client_closed) = mpsc::channel();
    let url = serve(b"data: hello\n\n".to_vec(), Then::AwaitClientClose(closed));
    let response = fetch(&runtime, &url);
    let (_view, stream, cx) = open_viewer(&runtime, response, cx);
    let (_log, store) = log_and_store(&stream, cx);
    cx.condition(&store, |store, _| !store.is_empty()).await;
    draw_window(cx);

    let stop = cx
        .debug_bounds(STOP_BUTTON_SELECTOR)
        .expect("Stop is on screen while the stream is open");
    cx.simulate_click(stop.center(), gpui::Modifiers::none());
    cx.condition(&stream, |stream, _| {
        *stream.state() == StreamState::Closed(CloseReason::Client)
    })
    .await;
    draw_window(cx);

    client_closed
        .recv_timeout(WAIT)
        .expect("Stop closes the connection: the server sees the client go");
    assert!(
        status_reads("Stopped", cx),
        "the status line says the stream was stopped"
    );
    assert!(
        !status_reads(STREAMING_TEXT, cx),
        "a stopped stream no longer reads \"Streaming…\""
    );
    assert!(
        cx.debug_bounds(STOP_BUTTON_SELECTOR).is_none(),
        "a closed stream has nothing to stop"
    );
    let last = cx.read(|cx| store.read(cx).events().last().cloned());
    assert!(
        matches!(
            last,
            Some(SessionEvent::Closed {
                reason: CloseReason::Client
            })
        ),
        "the close is the log's last row"
    );
}

#[gpui::test]
async fn ten_thousand_sse_events_render_only_visible_rows(cx: &mut TestAppContext) {
    const EVENTS: usize = 10_000;
    let runtime = runtime();
    let events: Vec<u8> = (0..EVENTS)
        .flat_map(|index| format!("data: event {index}\n\n").into_bytes())
        .collect();
    let url = serve(events, Then::Close);
    let response = fetch(&runtime, &url);
    let (_view, stream, cx) = open_viewer(&runtime, response, cx);
    let (log, store) = log_and_store(&stream, cx);

    cx.condition(&stream, |stream, _| {
        matches!(stream.state(), StreamState::Closed(_))
    })
    .await;
    draw_window(cx);
    draw_window(cx);

    let (len, inline_bytes) = cx.read(|cx| {
        let store = store.read(cx);
        (store.len(), store.inline_bytes())
    });
    assert_eq!(len, EVENTS + 1, "every event and the close are rows");
    assert!(
        inline_bytes < 200 * 1024,
        "10,000 short events hold their payloads only, got {inline_bytes} bytes"
    );
    assert!(
        status_reads("Closed by the server", cx),
        "the server's close is the status line's reason"
    );
    // The log follows the stream to its end: the newest rows are on screen.
    let drawn: Vec<usize> = (0..len)
        .filter(|&seq| row_is_drawn(&log, seq, cx))
        .collect();
    assert!(
        (2..=128).contains(&drawn.len()),
        "only the rows the window can show may render; {} did",
        drawn.len()
    );
    assert_eq!(drawn.last(), Some(&(len - 1)), "the last row is on screen");
    assert!(
        !row_is_drawn(&log, 0, cx),
        "the first row scrolled away and does not render"
    );
}
