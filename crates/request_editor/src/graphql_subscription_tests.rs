//! GraphQL subscriptions in the editor against a one-connection
//! `graphql-transport-ws` server: Subscribe replaces Send, `next` events land in the
//! Message log, and Unsubscribe sends `complete`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use api_model::{Auth, GraphQlRequest, ItemId, SessionEvent};
use futures::{SinkExt as _, StreamExt as _};
use gpui::{App, Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use ui::test_support::{draw_window, init_test};
use websocket_client::graphql_ws::GRAPHQL_TRANSPORT_WS;

use super::SubscriptionPhase;
use crate::graphql_editor::GraphQlEditor;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

/// Acks, sends two `next` events, then waits; sets `completed` on the client's `complete`.
fn start_server(runtime: &tokio::runtime::Runtime, completed: Arc<AtomicBool>) -> String {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("bind");
    let address = listener.local_addr().expect("address");
    runtime.spawn(async move {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        #[allow(clippy::result_large_err)]
        let callback = |_: &Request, mut response: Response| {
            response.headers_mut().insert(
                "sec-websocket-protocol",
                HeaderValue::from_static(GRAPHQL_TRANSPORT_WS),
            );
            Ok(response)
        };
        let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
            return;
        };
        while let Some(Ok(frame)) = socket.next().await {
            let Ok(text) = frame.to_text() else { continue };
            let Ok(value) = serde_json::from_str::<Value>(text) else {
                continue;
            };
            match value["type"].as_str() {
                Some("connection_init") => {
                    let ack = json!({"type": "connection_ack"}).to_string();
                    socket.send(Frame::text(ack)).await.ok();
                }
                Some("subscribe") => {
                    for count in 1..=2 {
                        let next = json!({"id": "1", "type": "next", "payload": {"data": {"count": count}}});
                        socket.send(Frame::text(next.to_string())).await.ok();
                    }
                }
                Some("complete") => completed.store(true, Ordering::SeqCst),
                _ => {}
            }
        }
    });
    format!("http://{address}/graphql")
}

fn request(url: String, query: &str) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Counter"),
        url,
        headers: Vec::new(),
        auth: Auth::None,
        query: query.to_string(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

async fn wait_until(
    editor: &Entity<GraphQlEditor>,
    cx: &mut VisualTestContext,
    done: impl Fn(&GraphQlEditor, &App) -> bool,
) {
    let executor = cx.executor();
    for _ in 0..200 {
        executor.run_until_parked();
        if cx.read(|cx| done(editor.read(cx), cx)) {
            return;
        }
        executor.timer(Duration::from_millis(50)).await;
    }
    panic!("the condition did not hold within 10 seconds");
}

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    request: GraphQlRequest,
    cx: &'a mut TestAppContext,
) -> (Entity<GraphQlEditor>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(move |window, cx| GraphQlEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

fn received_count(editor: &GraphQlEditor, cx: &App) -> usize {
    editor
        .subscription_store()
        .read(cx)
        .events()
        .iter()
        .filter(|event| matches!(event, SessionEvent::Received(_)))
        .count()
}

#[gpui::test]
fn subscription_operation_shows_subscribe(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (editor, cx) = open_editor(
        &runtime,
        request(
            String::from("http://127.0.0.1:1/graphql"),
            "query Q { a } subscription S { count }",
        ),
        cx,
    );
    // Two operations: the first (a query) is chosen, so Send stays.
    cx.read(|cx| assert!(!editor.read(cx).shows_subscription()));
    editor.update(cx, |editor, cx| {
        editor.set_operation_name(String::from("S"), cx)
    });
    draw_window(cx);
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert!(editor.shows_subscription());
        assert_eq!(editor.subscription_phase(), SubscriptionPhase::Idle);
    });
}

#[gpui::test]
async fn events_append_to_message_log(cx: &mut TestAppContext) {
    let runtime = runtime();
    let url = start_server(&runtime, Arc::new(AtomicBool::new(false)));
    let (editor, cx) = open_editor(&runtime, request(url, "subscription { count }"), cx);
    editor.update(cx, |editor, cx| editor.subscribe(cx));
    wait_until(&editor, cx, |editor, cx| received_count(editor, cx) == 2).await;
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.subscription_phase(), SubscriptionPhase::Open);
        assert!(editor.is_subscribed());
        assert!(editor.inline_error().is_none());
    });
    draw_window(cx);
}

#[gpui::test]
async fn unsubscribe_sends_complete(cx: &mut TestAppContext) {
    let runtime = runtime();
    let completed = Arc::new(AtomicBool::new(false));
    let url = start_server(&runtime, completed.clone());
    let (editor, cx) = open_editor(&runtime, request(url, "subscription { count }"), cx);
    editor.update(cx, |editor, cx| editor.subscribe(cx));
    wait_until(&editor, cx, |editor, cx| received_count(editor, cx) == 2).await;
    editor.update(cx, |editor, cx| editor.unsubscribe(cx));
    wait_until(&editor, cx, |editor, _| {
        editor.subscription_phase() == SubscriptionPhase::Ended
    })
    .await;
    let executor = cx.executor();
    for _ in 0..100 {
        if completed.load(Ordering::SeqCst) {
            break;
        }
        executor.timer(Duration::from_millis(50)).await;
    }
    assert!(
        completed.load(Ordering::SeqCst),
        "the server saw `complete`"
    );
    cx.read(|cx| assert!(!editor.read(cx).is_subscribed()));
}
