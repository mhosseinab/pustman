//! The Raw view follows the stream only when its lines overflow: a few lines that fit
//! stay at the top, the first line unclipped.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use api_model::Method;
use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::{
    RequestBody, ReqwestTransport, ResolvedRequest, Response, SendSettings, Transport as _,
};
use ui::test_support::{draw_window, init_test};

use super::{SseBodyPane, SseMode};
use crate::ResponseView;

/// Serve one SSE response with `events` as its body, then close.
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
        let head = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
            connection: close\r\n\r\n";
        if socket.write_all(head).is_ok() && socket.write_all(&events).is_ok() {
            socket.flush().ok();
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

fn open_pane<'a>(
    runtime: &tokio::runtime::Runtime,
    events: Vec<u8>,
    cx: &'a mut TestAppContext,
) -> (Entity<SseBodyPane>, &'a mut VisualTestContext) {
    let response = fetch(runtime, &serve(events));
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
    let pane = cx
        .read(|cx| view.read(cx).sse_pane().cloned())
        .expect("an event-stream response gets the Events | Raw pane");
    draw_window(cx);
    (pane, cx)
}

#[gpui::test]
async fn test_lines_that_fit_stay_at_the_top_while_following(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (pane, cx) = open_pane(&runtime, b"data: one\n\ndata: two\n\n".to_vec(), cx);
    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Raw, cx));
    let raw = cx.read(|cx| pane.read(cx).raw().clone());
    cx.condition(&raw, |raw, _| raw.lines().len() >= 4).await;
    draw_window(cx);
    draw_window(cx);

    let offset = cx.read(|cx| raw.read(cx).scroll_handle().0.borrow().base_handle.offset());
    assert_eq!(
        offset.y,
        gpui::Pixels::ZERO,
        "nothing overflows, so nothing scrolls"
    );
}
