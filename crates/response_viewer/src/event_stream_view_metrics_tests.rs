//! An event stream's response line fills in Time and Size once the stream closes: they
//! cannot be measured while it runs, but stay unmeasured no longer than that.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use api_model::Method;
use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{
    RequestBody, ReqwestTransport, ResolvedRequest, Response, SendSettings, Transport as _,
};
use ui::test_support::{draw_window, init_test};

use super::StreamState;
use crate::status_line::status_meta_selector;
use crate::{EventStreamView, ResponseView};

/// What an unmeasured metric shows.
const UNMEASURED: &str = "—";

const SSE_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
    cache-control: no-cache\r\nconnection: close\r\n\r\n";

/// Serve one SSE response on `127.0.0.1`: the head and `events`, then close.
fn serve(events: Vec<u8>) -> String {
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
            // The client went away; the test's own wait reports it.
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

fn shown(selector: String, cx: &mut VisualTestContext) -> bool {
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(selector).is_some()
}

#[gpui::test]
async fn test_a_closed_stream_shows_the_bytes_it_carried_as_its_size(cx: &mut TestAppContext) {
    let runtime = runtime();
    let response = fetch(&runtime, &serve(b"data: hi\n\n".to_vec()));
    let (_view, stream, cx) = open_viewer(&runtime, response, cx);

    cx.condition(&stream, |stream, _| {
        matches!(stream.state(), StreamState::Closed(_))
    })
    .await;
    draw_window(cx);

    assert!(
        shown(status_meta_selector("Size", "10 B"), cx),
        "the size is the bytes the stream carried"
    );
    assert!(
        !shown(status_meta_selector("Time", UNMEASURED), cx),
        "the time is measured once the stream closed"
    );
}
