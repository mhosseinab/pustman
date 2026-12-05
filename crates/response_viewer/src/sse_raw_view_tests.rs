//! The SSE Raw view: the Events | Raw switch shows the bytes exactly as received —
//! comment lines and CRLF included — and each view keeps its own scroll across switches.
//!
//! `http_engine` builds an `EventStream` only from a live body, so the responses cross a
//! real loopback socket through `ReqwestTransport`, as in `event_stream_view_tests.rs`.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use api_model::Method;
use gpui::{Entity, ScrollStrategy, TestAppContext, VisualTestContext};
use http_engine::{
    RequestBody, ReqwestTransport, ResolvedRequest, Response, SendSettings, Transport as _,
};
use ui::test_support::{draw_window, init_test};

use super::{CR_MARKER, RAW_TEXT_SELECTOR, RAW_TRUNCATED_SELECTOR, SseBodyPane, SseMode};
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

fn is_drawn(selector: String, cx: &mut VisualTestContext) -> bool {
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(selector).is_some()
}

#[gpui::test]
async fn raw_view_shows_bytes_including_comments_and_crlf(cx: &mut TestAppContext) {
    let runtime = runtime();
    let bytes =
        b": keep-alive\r\nevent: order.updated\r\ndata: {\"id\":1}\r\n\r\ndata: plain\n\n".to_vec();
    let (pane, cx) = open_pane(&runtime, bytes, cx);
    assert_eq!(cx.read(|cx| pane.read(cx).mode()), SseMode::Events);

    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Raw, cx));
    let raw = cx.read(|cx| pane.read(cx).raw().clone());
    cx.condition(&raw, |raw, _| raw.lines().len() >= 6).await;
    draw_window(cx);

    let (texts, comments) = cx.read(|cx| {
        let raw = raw.read(cx);
        (
            raw.lines()
                .iter()
                .map(|line| line.display_text())
                .collect::<Vec<_>>(),
            raw.lines()
                .iter()
                .map(|line| line.is_comment)
                .collect::<Vec<_>>(),
        )
    });
    assert_eq!(
        texts,
        vec![
            format!(": keep-alive{CR_MARKER}"),
            format!("event: order.updated{CR_MARKER}"),
            format!("data: {{\"id\":1}}{CR_MARKER}"),
            CR_MARKER.to_owned(),
            "data: plain".to_owned(),
            String::new(),
        ],
        "every byte as received: CR as its marker, LF ending a line, nothing reformatted"
    );
    assert_eq!(comments, vec![true, false, false, false, false, false]);
    assert!(
        is_drawn(RAW_TEXT_SELECTOR.to_owned(), cx),
        "the Raw pane shows"
    );
    let first = cx.read(|cx| raw.read(cx).line_element_id(0));
    assert!(is_drawn(first.to_string(), cx), "the comment line is drawn");
    assert!(
        !is_drawn(RAW_TRUNCATED_SELECTOR.to_owned(), cx),
        "nothing was dropped, so no banner"
    );
}

#[gpui::test]
async fn switching_views_keeps_scroll_per_view(cx: &mut TestAppContext) {
    let runtime = runtime();
    let mut bytes = Vec::new();
    for index in 0..400 {
        bytes.extend_from_slice(format!("data: event {index}\n\n").as_bytes());
    }
    let (pane, cx) = open_pane(&runtime, bytes, cx);
    let events = cx.read(|cx| pane.read(cx).events().clone());
    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Raw, cx));
    let raw = cx.read(|cx| pane.read(cx).raw().clone());
    cx.condition(&raw, |raw, _| raw.lines().len() >= 800).await;
    draw_window(cx);

    let handle = cx.read(|cx| raw.read(cx).scroll_handle().clone());
    handle.scroll_to_item(200, ScrollStrategy::Top);
    draw_window(cx);
    let offset = handle.0.borrow().base_handle.offset();
    assert!(offset.y < gpui::Pixels::ZERO, "the Raw view scrolled down");

    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Events, cx));
    draw_window(cx);
    assert!(
        !is_drawn(RAW_TEXT_SELECTOR.to_owned(), cx),
        "Events shows instead"
    );
    assert_eq!(
        cx.read(|cx| pane.read(cx).events().clone()),
        events,
        "the Events view is the same one, its scroll with it"
    );

    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Raw, cx));
    draw_window(cx);
    assert_eq!(
        handle.0.borrow().base_handle.offset(),
        offset,
        "the Raw view comes back where it was left"
    );
}

#[gpui::test]
async fn hidden_raw_view_skips_refresh_then_loads_on_switch(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (pane, cx) = open_pane(&runtime, b"data: one\n\n".to_vec(), cx);
    let events = cx.read(|cx| pane.read(cx).events().clone());
    cx.condition(&events, |events, _| {
        *events.state() != crate::event_stream_view::StreamState::Streaming
    })
    .await;
    let raw = cx.read(|cx| pane.read(cx).raw().clone());
    cx.run_until_parked();
    assert!(
        cx.read(|cx| raw.read(cx).lines().is_empty() && raw.read(cx).is_stale()),
        "hidden, the Raw view only marks its lines stale"
    );

    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Raw, cx));
    cx.condition(&raw, |raw, _| raw.lines().len() == 2).await;
    assert!(!cx.read(|cx| raw.read(cx).is_stale()));
    draw_window(cx);
    assert!(
        is_drawn(super::RAW_STATUS_SELECTOR.to_owned(), cx),
        "Raw shows the stream status"
    );
}

#[gpui::test]
async fn truncation_banner_says_how_much_was_dropped(cx: &mut TestAppContext) {
    let runtime = runtime();
    let limit = http_engine::event_stream::RAW_BUFFER_BYTES;
    let mut bytes = Vec::new();
    while bytes.len() < limit + 4096 {
        bytes.extend_from_slice(b"data: 0123456789abcdef\n\n");
    }
    let expected = u64::try_from(bytes.len() - limit).expect("a small count");
    let (pane, cx) = open_pane(&runtime, bytes, cx);
    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Raw, cx));
    let raw = cx.read(|cx| pane.read(cx).raw().clone());
    cx.condition(&raw, move |raw, _| raw.dropped() == expected)
        .await;
    draw_window(cx);
    let text = super::truncated_text(expected);
    assert!(text.contains(&ui::format_size(expected)));
    assert!(
        is_drawn(format!("{RAW_TRUNCATED_SELECTOR}-{text}"), cx),
        "the banner says how much was dropped"
    );
}

#[test]
fn long_line_is_capped_and_cr_runs_merge() {
    use http_engine::event_stream::RawSnapshot;
    let mut bytes = b"a\r\r\rb\n".to_vec();
    bytes.extend(std::iter::repeat_n(b'x', super::MAX_LINE_BYTES + 100));
    let lines = super::raw_lines(&RawSnapshot { bytes, dropped: 0 });
    assert_eq!(lines[0].runs.len(), 3, "three CRs are one muted run");
    assert_eq!(
        lines[0].display_text(),
        format!("a{CR_MARKER}{CR_MARKER}{CR_MARKER}b")
    );
    assert_eq!(lines[1].text.len(), super::MAX_LINE_BYTES);
    assert_eq!(lines[1].hidden_bytes, 100);
    assert!(
        !format!("{:?}", lines[1]).contains("xxx"),
        "Debug never prints the payload"
    );
}
