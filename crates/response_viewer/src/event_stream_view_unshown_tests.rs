//! A spill failure that arrives before the view's first frame is kept and shown once
//! the view knows its window, never dropped.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;

use api_model::{Method, SecretValues, SessionError, SessionEvent};
use gpui::{AppContext as _, TestAppContext};
use http_engine::{
    RequestBody, ReqwestTransport, ResolvedRequest, Response, ResponseBody, SendSettings,
    Transport as _,
};
use ui::test_support::{draw_window, init_test};

use super::{EventStreamView, Prepared};
use crate::session_store::SessionStore;

const SSE_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
    cache-control: no-cache\r\nconnection: close\r\n\r\n";

/// What the scripted server does after writing its events.
enum Then {
    /// Keep the connection open until the client closes it, then report that.
    AwaitClientClose(mpsc::Sender<()>),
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

#[gpui::test]
async fn test_a_spill_failure_before_the_first_frame_waits_for_the_window(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (closed_sender, _closed) = mpsc::channel();
    let response = fetch(
        &runtime,
        &serve(Vec::new(), Then::AwaitClientClose(closed_sender)),
    );
    let ResponseBody::EventStream(stream) = response.body else {
        panic!("an event-stream response carries its stream");
    };
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
    });
    let view = cx.new(|cx| EventStreamView::new(stream, cx));
    let event = runtime
        .block_on(SessionStore::prepare(
            SessionEvent::Error(SessionError {
                message: "Could not store a large message".to_owned(),
            }),
            &SecretValues::new(),
        ))
        .expect("an error event prepares");
    view.update(cx, |view, cx| {
        view.store_batch(
            vec![Prepared {
                event,
                len: 0,
                closed: None,
                spill_failure: Some("Could not store a large message".to_owned()),
            }],
            cx,
        )
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.unshown_failures.len()),
        1,
        "with no window yet, the failure waits"
    );

    let (_shown, cx) = cx.add_window_view(|_, _| HostOf(view.clone()));
    draw_window(cx);
    cx.run_until_parked();

    assert!(
        view.read_with(cx, |view, _| view.unshown_failures.is_empty()),
        "the first frame hands the waiting failure to the window"
    );
}

/// A root that shows the view, so its first frame runs in a window.
struct HostOf(gpui::Entity<EventStreamView>);

impl gpui::Render for HostOf {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        self.0.clone()
    }
}
