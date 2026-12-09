//! The SSE Raw view follows the stream while it is scrolled to the end and stops once the
//! user scrolls up; the Events | Raw switch answers a click on a segment and the arrow
//! keys on the bar; and the Events list keeps its place while Raw shows.
//!
//! The responses cross a real loopback socket through `ReqwestTransport`, as in
//! `sse_raw_view_tests.rs`: `http_engine` builds an `EventStream` only from a live body.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

use api_model::Method;
use gpui::{Entity, Focusable as _, ScrollStrategy, TestAppContext, VisualTestContext};
use http_engine::{
    RequestBody, ReqwestTransport, ResolvedRequest, Response, SendSettings, Transport as _,
};
use ui::test_support::{draw_window, init_test, press_key};

use super::{RAW_TEXT_SELECTOR, SseBodyPane, SseMode, SseRawView};
use crate::event_stream_view::StreamState;
use crate::{ResponseView, child_id};

/// Serve one SSE response: `first`, then each batch `more` hands over, then close once
/// `more` is dropped.
fn serve(first: Vec<u8>, more: mpsc::Receiver<Vec<u8>>) -> String {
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
        if socket.write_all(head).is_err() || socket.write_all(&first).is_err() {
            return;
        }
        if socket.flush().is_err() {
            return;
        }
        while let Ok(batch) = more.recv() {
            if socket.write_all(&batch).is_err() || socket.flush().is_err() {
                return;
            }
        }
    });
    format!("http://{address}/events")
}

fn events(range: std::ops::Range<usize>) -> Vec<u8> {
    range
        .flat_map(|index| format!("data: event {index}\n\n").into_bytes())
        .collect()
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
    url: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<SseBodyPane>, &'a mut VisualTestContext) {
    let response = fetch(runtime, url);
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
    let selector: &'static str = selector.leak();
    cx.debug_bounds(selector).is_some()
}

/// Whether the Raw view's `index`th line is on screen.
fn raw_line_is_drawn(raw: &Entity<SseRawView>, index: usize, cx: &mut VisualTestContext) -> bool {
    let id = cx.read(|cx| {
        let raw = raw.read(cx);
        raw.lines()
            .get(index)
            .map(|line| raw.line_element_id(line.offset))
    });
    id.is_some_and(|id| is_drawn(id.to_string(), cx))
}

/// Wait until the Raw view holds at least `count` lines, failing with what it holds.
async fn wait_for_lines(raw: &Entity<SseRawView>, count: usize, cx: &mut VisualTestContext) {
    for _ in 0..300 {
        if cx.read(|cx| raw.read(cx).lines().len()) >= count {
            return;
        }
        cx.executor().timer(Duration::from_millis(10)).await;
        cx.run_until_parked();
    }
    let held = cx.read(|cx| raw.read(cx).lines().len());
    panic!("the Raw view should hold {count} lines, it holds {held}");
}

fn last_line(raw: &Entity<SseRawView>, cx: &VisualTestContext) -> usize {
    cx.read(|cx| raw.read(cx).lines().len()) - 1
}

#[gpui::test]
async fn raw_view_follows_new_bytes_at_the_end_and_stops_when_scrolled_up(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (more, batches) = mpsc::channel();
    // 200 events are 400 lines: far more than the window shows.
    let url = serve(events(0..200), batches);
    let (pane, cx) = open_pane(&runtime, &url, cx);
    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Raw, cx));
    let raw = cx.read(|cx| pane.read(cx).raw().clone());
    wait_for_lines(&raw, 400, cx).await;
    draw_window(cx);
    draw_window(cx);
    assert!(
        raw_line_is_drawn(&raw, last_line(&raw, cx), cx),
        "the view starts at the end"
    );
    assert!(!raw_line_is_drawn(&raw, 0, cx), "the content overflows");

    more.send(events(200..300)).expect("the server takes more");
    wait_for_lines(&raw, 600, cx).await;
    draw_window(cx);
    draw_window(cx);
    assert!(
        raw_line_is_drawn(&raw, last_line(&raw, cx), cx),
        "at the end, new bytes keep the view at the last line"
    );

    let handle = cx.read(|cx| raw.read(cx).scroll_handle().clone());
    handle.scroll_to_item(0, ScrollStrategy::Top);
    draw_window(cx);
    assert!(raw_line_is_drawn(&raw, 0, cx), "scrolled up to the top");

    more.send(events(300..400)).expect("the server takes more");
    wait_for_lines(&raw, 800, cx).await;
    draw_window(cx);
    draw_window(cx);
    assert!(
        raw_line_is_drawn(&raw, 0, cx),
        "scrolled up, the view stays where the user left it"
    );
    assert!(
        !raw_line_is_drawn(&raw, last_line(&raw, cx), cx),
        "scrolled up, new bytes do not pull the view to the end"
    );
    drop(more);
}

#[gpui::test]
async fn clicking_a_segment_switches_between_events_and_raw(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (_more, batches) = mpsc::channel();
    let url = serve(events(0..3), batches);
    let (pane, cx) = open_pane(&runtime, &url, cx);
    let base = cx.read(|cx| pane.read(cx).base.clone());

    let raw_tab = cx
        .debug_bounds(child_id(&base, "raw").to_string().leak())
        .expect("the Raw segment is on screen");
    cx.simulate_click(raw_tab.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(cx.read(|cx| pane.read(cx).mode()), SseMode::Raw);
    assert!(is_drawn(RAW_TEXT_SELECTOR.to_owned(), cx), "Raw shows");

    let events_tab = cx
        .debug_bounds(child_id(&base, "events").to_string().leak())
        .expect("the Events segment is on screen");
    cx.simulate_click(events_tab.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(cx.read(|cx| pane.read(cx).mode()), SseMode::Events);
    assert!(
        !is_drawn(RAW_TEXT_SELECTOR.to_owned(), cx),
        "Events shows instead"
    );
}

#[gpui::test]
async fn the_arrow_keys_on_the_switch_move_between_events_and_raw(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (_more, batches) = mpsc::channel();
    let url = serve(events(0..3), batches);
    let (pane, cx) = open_pane(&runtime, &url, cx);
    let bar_focus = cx.read(|cx| pane.read(cx).mode_bar.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&bar_focus, cx));
    // The bar's key handlers register when the focused frame paints.
    draw_window(cx);

    press_key(cx, "right");
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(cx.read(|cx| pane.read(cx).mode()), SseMode::Raw);
    assert!(is_drawn(RAW_TEXT_SELECTOR.to_owned(), cx), "Raw shows");

    press_key(cx, "left");
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(cx.read(|cx| pane.read(cx).mode()), SseMode::Events);
    assert!(!is_drawn(RAW_TEXT_SELECTOR.to_owned(), cx));
}

#[gpui::test]
async fn the_events_list_keeps_its_place_across_a_switch_to_raw_and_back(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (more, batches) = mpsc::channel();
    let url = serve(events(0..400), batches);
    drop(more);
    let (pane, cx) = open_pane(&runtime, &url, cx);
    let events_view = cx.read(|cx| pane.read(cx).events().clone());
    cx.condition(&events_view, |events, _| {
        matches!(events.state(), StreamState::Closed(_))
    })
    .await;
    draw_window(cx);
    let log = cx.read(|cx| events_view.read(cx).log().clone());
    let rows = cx.read(|cx| log.read(cx).store().read(cx).len());

    // Move the list to the middle: Home, then two pages down.
    let log_focus = cx.read(|cx| log.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&log_focus, cx));
    draw_window(cx);
    for key in ["home", "pagedown", "pagedown"] {
        press_key(cx, key);
        draw_window(cx);
    }
    let drawn_rows = |cx: &mut VisualTestContext| -> Vec<usize> {
        (0..rows)
            .filter(|&seq| {
                let id = cx.read(|cx| log.read(cx).row_element_id(seq));
                is_drawn(id.to_string(), cx)
            })
            .collect()
    };
    let before = drawn_rows(cx);
    assert!(!before.is_empty());
    assert!(!before.contains(&0), "the list is scrolled off the top");
    assert!(
        !before.contains(&(rows - 1)),
        "the list is scrolled off the end"
    );

    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Raw, cx));
    let raw = cx.read(|cx| pane.read(cx).raw().clone());
    cx.condition(&raw, |raw, _| !raw.lines().is_empty()).await;
    draw_window(cx);
    assert!(is_drawn(RAW_TEXT_SELECTOR.to_owned(), cx));
    pane.update(cx, |pane, cx| pane.set_mode(SseMode::Events, cx));
    draw_window(cx);
    draw_window(cx);

    assert_eq!(
        drawn_rows(cx),
        before,
        "the Events list comes back where it was left"
    );
}
