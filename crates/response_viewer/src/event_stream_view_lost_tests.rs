//! An event stream that ends without a close of its own reads "Connection lost": the
//! body broke off mid-response, or the reader went away under the view. And Stop, pressed
//! from the keyboard, hands focus to the log rather than dropping it with the button.
//!
//! The responses cross a real loopback socket through `ReqwestTransport`, as in
//! `event_stream_view_tests.rs`: `http_engine` builds an `EventStream` only from a live body.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

use api_model::{CloseReason, Method, SessionEvent};
use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use http_engine::{
    RequestBody, ReqwestTransport, ResolvedRequest, Response, SendSettings, Transport as _,
};
use ui::test_support::{draw_window, init_test, press_key};

use super::{STOP_BUTTON_SELECTOR, STREAM_STATUS_SELECTOR, StreamState};
use crate::{EventStreamView, ResponseView};

/// Long enough for a loopback exchange on a loaded machine.
const WAIT: Duration = Duration::from_secs(20);

/// Serve one response on `127.0.0.1`: `head`, then `body`, then close the connection once
/// `close` fires (or at once without one).
fn serve(head: &'static [u8], body: &'static [u8], close: Option<mpsc::Receiver<()>>) -> String {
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
        if socket.write_all(head).is_err() || socket.write_all(body).is_err() {
            return;
        }
        if socket.flush().is_err() {
            return;
        }
        if let Some(close) = close
            && close.recv_timeout(WAIT).is_err()
        {
            // The test is done with the connection either way.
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

fn open_stream<'a>(
    runtime: &tokio::runtime::Runtime,
    response: Response,
    cx: &'a mut TestAppContext,
) -> (Entity<EventStreamView>, &'a mut VisualTestContext) {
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
    (stream, cx)
}

fn status_reads(text: &str, cx: &mut VisualTestContext) -> bool {
    draw_window(cx);
    let selector: &'static str = format!("{STREAM_STATUS_SELECTOR}-{text}").leak();
    cx.debug_bounds(selector).is_some()
}

const OPEN_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
    cache-control: no-cache\r\nconnection: close\r\n\r\n";

#[gpui::test]
async fn a_body_that_breaks_off_mid_response_reads_connection_lost(cx: &mut TestAppContext) {
    let runtime = runtime();
    // The head promises more than the server sends before it hangs up: the body ends in
    // an error, not in the server's orderly close.
    let head = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
        content-length: 4096\r\n\r\n";
    let url = serve(head, b"data: hello\n\n", None);
    let response = fetch(&runtime, &url);
    let (stream, cx) = open_stream(&runtime, response, cx);

    cx.condition(&stream, |stream, _| {
        matches!(stream.state(), StreamState::Closed(_))
    })
    .await;

    assert_eq!(
        cx.read(|cx| stream.read(cx).state().clone()),
        StreamState::Closed(CloseReason::Lost),
        "the server never closed the stream: it was lost"
    );
    assert!(status_reads("Connection lost", cx));
    assert!(
        cx.debug_bounds(STOP_BUTTON_SELECTOR).is_none(),
        "a lost stream has nothing to stop"
    );
    let store = cx.read(|cx| stream.read(cx).log().read(cx).store().clone());
    let events = cx.read(|cx| store.read(cx).events().to_vec());
    assert!(
        matches!(events.first(), Some(SessionEvent::Received(_))),
        "the event before the break is kept"
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Error(_))),
        "the break is a row of the log"
    );
}

#[gpui::test]
async fn a_reader_that_goes_away_without_a_close_reads_connection_lost(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (close, close_receiver) = mpsc::channel();
    let url = serve(OPEN_HEAD, b"data: hello\n\n", Some(close_receiver));
    let response = fetch(&runtime, &url);
    let (stream, cx) = open_stream(&runtime, response, cx);
    let store = cx.read(|cx| stream.read(cx).log().read(cx).store().clone());
    cx.condition(&store, |store, _| !store.is_empty()).await;
    assert_eq!(
        cx.read(|cx| stream.read(cx).state().clone()),
        StreamState::Streaming
    );

    // The runtime the reader runs on goes away: the reader ends without the stream's
    // close ever reaching the view.
    runtime.shutdown_background();
    cx.condition(&stream, |stream, _| {
        matches!(stream.state(), StreamState::Closed(_))
    })
    .await;

    assert_eq!(
        cx.read(|cx| stream.read(cx).state().clone()),
        StreamState::Closed(CloseReason::Lost)
    );
    assert!(status_reads("Connection lost", cx));
    assert!(
        !cx.read(|cx| store
            .read(cx)
            .events()
            .iter()
            .any(|event| matches!(event, SessionEvent::Closed { .. }))),
        "no close arrived: the view said so on its own"
    );
    if close.send(()).is_err() {
        // The server thread already gave up.
    }
}

#[gpui::test]
async fn pressing_stop_from_the_keyboard_moves_focus_to_the_log(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (close, close_receiver) = mpsc::channel();
    let url = serve(OPEN_HEAD, b"data: hello\n\n", Some(close_receiver));
    let response = fetch(&runtime, &url);
    let (stream, cx) = open_stream(&runtime, response, cx);
    let store = cx.read(|cx| stream.read(cx).log().read(cx).store().clone());
    cx.condition(&store, |store, _| !store.is_empty()).await;
    draw_window(cx);

    let stop_focus = cx.read(|cx| stream.read(cx).stop_focus.clone());
    cx.update(|window, cx| window.focus(&stop_focus, cx));
    draw_window(cx);
    press_key(cx, "enter");
    cx.condition(&stream, |stream, _| {
        *stream.state() == StreamState::Closed(CloseReason::Client)
    })
    .await;
    draw_window(cx);

    assert!(
        cx.debug_bounds(STOP_BUTTON_SELECTOR).is_none(),
        "the Stop button is gone"
    );
    let log_focus = cx.read(|cx| stream.read(cx).log().read(cx).focus_handle(cx));
    assert!(
        cx.update(|window, _| log_focus.is_focused(window)),
        "the keyboard lands on the log, not on nothing"
    );
    if close.send(()).is_err() {
        // The server thread already gave up.
    }
}
