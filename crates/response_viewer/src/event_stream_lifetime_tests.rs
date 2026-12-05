//! The event-stream view's lifetime (REQ-SSE-01, REQ-HTTP-12): the connection goes with
//! the view that shows it — a new response or a cleared viewer closes it — Escape
//! (`request::Cancel`) stops an open stream and otherwise leaves the key to the next
//! handler, and the reader never holds more than its byte budget for a slow foreground.
//!
//! The streams cross a real loopback socket through `ReqwestTransport` (the
//! `event_stream_view_tests` shape); every wait is bounded.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

use api_model::{CloseReason, Method};
use futures::FutureExt as _;
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div,
};
use http_engine::{
    RequestBody, ReqwestTransport, ResolvedRequest, Response, SendSettings, Transport as _,
};
use pustman_actions::request::Cancel;
use ui::test_support::{draw_window, init_test};

use crate::event_stream_view::{InFlight, MAX_IN_FLIGHT_BYTES, StreamState};
use crate::{EventStreamView, ResponseView};

const WAIT: Duration = Duration::from_secs(20);

const SSE_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
    cache-control: no-cache\r\nconnection: close\r\n\r\n";

/// Serve one SSE response on `127.0.0.1` that sends one event, then stays open until the
/// client closes it; the receiver hears of that close.
fn serve_until_client_closes() -> (String, mpsc::Receiver<()>) {
    let (closed, client_closed) = mpsc::channel();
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
        if socket.write_all(SSE_HEAD).is_err()
            || socket.write_all(b"data: hello\n\n").is_err()
            || socket.flush().is_err()
        {
            return;
        }
        loop {
            match socket.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        if closed.send(()).is_err() {
            // The test already gave up waiting.
        }
    });
    (format!("http://{address}/events"), client_closed)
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

/// A host above the response viewer that counts the `request::Cancel`s reaching it: the
/// request editor's place in the app.
struct Host {
    focus_handle: FocusHandle,
    response: Entity<ResponseView>,
    cancels: usize,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .key_context("Host")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|host, _: &Cancel, _, _| host.cancels += 1))
            .child(self.response.clone())
    }
}

/// A host showing `response` in a response viewer, the app's tokio runtime set to
/// `runtime` and Escape bound to `request::Cancel` as the keymaps bind it.
fn open_host<'a>(
    runtime: &tokio::runtime::Runtime,
    response: Response,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Host>,
    Entity<ResponseView>,
    &'a mut VisualTestContext,
) {
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        cx.bind_keys([KeyBinding::new("escape", Cancel, None)]);
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let response_view = cx.new(|cx| {
            let mut view = ResponseView::new(cx);
            view.set_response(response, cx);
            view
        });
        Host {
            focus_handle: cx.focus_handle(),
            response: response_view,
            cancels: 0,
        }
    });
    let response_view = cx.read(|cx| host.read(cx).response.clone());
    draw_window(cx);
    (host, response_view, cx)
}

fn event_stream(view: &Entity<ResponseView>, cx: &VisualTestContext) -> Entity<EventStreamView> {
    cx.read(|cx| view.read(cx).event_stream().cloned())
        .expect("an event-stream response is shown as a live log")
}

/// Wait until the stream's first event is in its log.
async fn first_event(stream: &Entity<EventStreamView>, cx: &mut VisualTestContext) {
    let store = cx.read(|cx| stream.read(cx).log().read(cx).store().clone());
    cx.condition(&store, |store, _| !store.is_empty()).await;
}

/// Let a dropped entity's release run.
fn flush(cx: &mut VisualTestContext) {
    cx.update(|_, _| {});
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
async fn a_new_response_closes_the_previous_stream(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (first_url, first_closed) = serve_until_client_closes();
    let (second_url, _second_closed) = serve_until_client_closes();
    let first = fetch(&runtime, &first_url);
    let second = fetch(&runtime, &second_url);
    let (_host, view, cx) = open_host(&runtime, first, cx);
    let old = event_stream(&view, cx);
    first_event(&old, cx).await;
    drop(old);
    // Something else still holds the first response (a save in flight, say): the view
    // closes its stream all the same.
    let kept = cx.read(|cx| view.read(cx).response().cloned());

    view.update(cx, |view, cx| view.set_response(second, cx));
    flush(cx);

    first_closed
        .recv_timeout(WAIT)
        .expect("the replaced stream's server sees its connection close");
    drop(kept);
}

#[gpui::test]
async fn dropping_the_view_closes_the_connection(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (url, closed) = serve_until_client_closes();
    let response = fetch(&runtime, &url);
    let (_host, view, cx) = open_host(&runtime, response, cx);
    let stream = event_stream(&view, cx);
    first_event(&stream, cx).await;
    drop(stream);

    view.update(cx, |view, cx| view.clear(cx));
    flush(cx);

    assert!(cx.read(|cx| view.read(cx).event_stream().is_none()));
    closed
        .recv_timeout(WAIT)
        .expect("the dropped view's connection closes");
}

#[gpui::test]
async fn escape_stops_an_open_stream_and_otherwise_propagates(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (url, closed) = serve_until_client_closes();
    let response = fetch(&runtime, &url);
    let (host, view, cx) = open_host(&runtime, response, cx);
    let stream = event_stream(&view, cx);
    first_event(&stream, cx).await;
    draw_window(cx);
    let log_focus = cx.read(|cx| stream.read(cx).log().read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&log_focus, cx));
    draw_window(cx);

    cx.simulate_keystrokes("escape");
    cx.condition(&stream, |stream, _| {
        *stream.state() == StreamState::Closed(CloseReason::Client)
    })
    .await;
    closed
        .recv_timeout(WAIT)
        .expect("Escape closes the connection");
    assert_eq!(
        cx.read(|cx| host.read(cx).cancels),
        0,
        "the open stream took the Escape"
    );

    draw_window(cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| host.read(cx).cancels),
        1,
        "with no stream open, Escape goes on to the next handler"
    );
}

#[test]
fn the_reader_waits_while_the_byte_budget_is_spent() {
    let in_flight = InFlight::default();
    assert!(
        in_flight
            .reserve(MAX_IN_FLIGHT_BYTES)
            .now_or_never()
            .is_some(),
        "the budget's worth fits"
    );
    let mut next = Box::pin(in_flight.reserve(1));
    assert!(
        next.as_mut().now_or_never().is_none(),
        "with the budget spent, the reader waits for the store"
    );
    in_flight.release(MAX_IN_FLIGHT_BYTES);
    assert!(
        next.as_mut().now_or_never().is_some(),
        "once the store took the batch, the reader goes on"
    );
    in_flight.release(1);
    assert!(
        in_flight
            .reserve(MAX_IN_FLIGHT_BYTES * 2)
            .now_or_never()
            .is_some(),
        "a message bigger than the budget still passes when nothing waits"
    );
}
