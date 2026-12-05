//! A dropped event stream end to end (REQ-SSE-03): the request's `sse_reconnect`
//! setting reaches the real transport, which reopens the request with `Last-Event-ID`
//! after a drop, and leaves the stream closed when the setting is off.
//!
//! The server's `retry: 0` makes the reconnect immediate, so nothing waits on a clock;
//! every wait on the loopback server is bounded, so a regression fails instead of hanging.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use api_model::{
    Auth, Body, CloseReason, HttpRequest, ItemId, Method, RequestSettings, SessionEvent,
};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{AppContext, TestAppContext};
use http_engine::event_stream::EventStream;
use http_engine::{HttpClient, ReqwestTransport, ResponseBody, SendInput, SendOwner};
use secrets::MemorySecretStore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;
use variables::ScopeStack;

const WAIT: Duration = Duration::from_secs(10);

const SSE_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
    cache-control: no-cache\r\nconnection: close\r\n\r\n";

/// Serve one connection per body in `bodies`, in order: read the request head, report it
/// on the returned channel, write the head and the body, then close. The last connection
/// stays open until the client closes it.
async fn serve(bodies: Vec<&'static [u8]>) -> (Url, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    let (heads, received) = mpsc::unbounded();
    tokio::spawn(async move {
        let count = bodies.len();
        for (index, body) in bodies.into_iter().enumerate() {
            let Ok((mut socket, _peer)) = listener.accept().await else {
                return;
            };
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match socket.read(&mut buffer).await {
                    Ok(0) | Err(_) => return,
                    Ok(read) => request.extend_from_slice(buffer.get(..read).unwrap_or_default()),
                }
            }
            if heads
                .unbounded_send(String::from_utf8_lossy(&request).to_ascii_lowercase())
                .is_err()
            {
                return;
            }
            if socket.write_all(SSE_HEAD).await.is_err() || socket.write_all(body).await.is_err() {
                return;
            }
            if socket.flush().await.is_err() {
                return;
            }
            if index + 1 == count {
                while matches!(socket.read(&mut buffer).await, Ok(read) if read > 0) {}
            }
        }
    });
    let url = Url::parse(&format!("http://{address}/events")).expect("a loopback URL");
    (url, received)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

fn send_input(url: &Url, reconnect: bool) -> SendInput {
    SendInput {
        request: HttpRequest {
            id: ItemId::new(),
            name: "event stream reconnect".to_string(),
            method: Method::Get,
            url: url.to_string(),
            params: Vec::new(),
            path_variables: Vec::new(),
            headers: Vec::new(),
            body: Body::None,
            auth: Auth::Inherit,
            settings: Some(RequestSettings {
                sse_reconnect: Some(reconnect),
                ..RequestSettings::default()
            }),
            examples: Vec::new(),
            extra: BTreeMap::new(),
        },
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_, _| None),
    }
}

async fn open(
    cx: &mut TestAppContext,
    runtime: &tokio::runtime::Runtime,
    url: &Url,
    reconnect: bool,
) -> EventStream {
    let transport = ReqwestTransport::new(runtime.handle().clone());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport)));
    let owner = SendOwner::Entity(cx.new(|_| ()).entity_id());
    let response = client
        .update(cx, |client, cx| {
            client.send_request_as(owner, send_input(url, reconnect), cx)
        })
        .await
        .expect("the send succeeds")
        .response;
    match response.body {
        ResponseBody::EventStream(stream) => stream,
        other => panic!("an event-stream response carries an event stream, got {other:?}"),
    }
}

fn next(runtime: &tokio::runtime::Runtime, stream: &EventStream) -> SessionEvent {
    runtime
        .block_on(async { tokio::time::timeout(WAIT, stream.next()).await })
        .expect("an event before the wait ends")
        .expect("the stream has not ended")
}

fn data(event: &SessionEvent) -> String {
    match event {
        SessionEvent::Received(message) => {
            String::from_utf8_lossy(message.payload.bytes()).into_owned()
        }
        other => panic!("expected an event, got {other:?}"),
    }
}

#[gpui::test]
async fn test_dropped_stream_resumes_with_last_event_id(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = runtime();
    let (url, mut heads) = runtime.block_on(serve(vec![
        b"retry: 0\nid: 7\ndata: first\n\n",
        b"data: second\n\n",
    ]));
    let stream = open(cx, &runtime, &url, true).await;

    assert_eq!(data(&next(&runtime, &stream)), "first");
    let second = next(&runtime, &stream);
    assert_eq!(data(&second), "second", "the stream resumed after the drop");

    let first_head = runtime.block_on(heads.next()).expect("the first request");
    assert!(!first_head.contains("last-event-id"));
    let second_head = runtime.block_on(heads.next()).expect("the reconnect");
    assert!(
        second_head.contains("last-event-id: 7\r\n"),
        "the reconnect resumes from the last event ID"
    );

    stream.stop();
    assert!(matches!(
        next(&runtime, &stream),
        SessionEvent::Closed {
            reason: CloseReason::Client
        }
    ));
}

#[gpui::test]
async fn test_dropped_stream_stays_closed_when_reconnect_is_off(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = runtime();
    let (url, mut heads) = runtime.block_on(serve(vec![
        b"retry: 0\nid: 7\ndata: first\n\n",
        b"data: never\n\n",
    ]));
    let stream = open(cx, &runtime, &url, false).await;

    assert_eq!(data(&next(&runtime, &stream)), "first");
    // The server's close ends the stream: the pump is gone, so nothing can reconnect.
    assert!(matches!(
        next(&runtime, &stream),
        SessionEvent::Closed {
            reason: CloseReason::Server { .. }
        }
    ));
    assert!(runtime.block_on(heads.next()).is_some());
    assert!(heads.try_recv().is_err(), "no second request was made");
}
