//! Streaming gRPC calls in the editor against `grpc_client`'s test server
//! (`streaming.Echo`): server-stream rows carry their message index, a client stream
//! sends then ends with the reply and `OK`, and Cancel ends with `CANCELLED`.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId, Payload, SessionEvent};
use gpui::{App, Entity, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use ui::test_support::{draw_window, init_test};

use super::StreamPhase;
use crate::grpc_editor::{Descriptors, GrpcEditor};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

fn request(target: String) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        target,
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: DescriptorSource::default(),
        extra: BTreeMap::new(),
    }
}

async fn wait_until(
    editor: &Entity<GrpcEditor>,
    cx: &mut VisualTestContext,
    done: impl Fn(&GrpcEditor, &App) -> bool,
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

/// An editor on the test server with `streaming.Echo/<method>` chosen.
async fn editor_on<'a>(
    runtime: &tokio::runtime::Runtime,
    server: &TestServer,
    method: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<GrpcEditor>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let target = server.address().to_string();
    let (editor, cx) =
        cx.add_window_view(move |window, cx| GrpcEditor::new(request(target), window, cx));
    draw_window(cx);
    wait_until(&editor, cx, |editor, _| {
        !matches!(editor.descriptors(), Descriptors::Loading)
    })
    .await;
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let index = editor
                .methods()
                .iter()
                .position(|each| each.service == "streaming.Echo" && each.method == method)
                .expect("the method is listed");
            editor.choose_method(index, window, cx);
        })
    });
    (editor, cx)
}

fn set_message(editor: &Entity<GrpcEditor>, message: &str, cx: &mut VisualTestContext) {
    cx.update(|_window, cx| {
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text(message, cx));
    });
    cx.run_until_parked();
}

fn ended(editor: &GrpcEditor) -> Option<(String, i32)> {
    match editor.stream_phase() {
        StreamPhase::Ended(status) => Some((status.code_name.to_string(), status.code)),
        _ => None,
    }
}

fn focus_editor(editor: &Entity<GrpcEditor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let handle = gpui::Focusable::focus_handle(editor.read(cx), cx);
        window.focus(&handle, cx);
    });
}

#[gpui::test]
async fn server_stream_rows_show_message_index(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = editor_on(&runtime, &server, "ServerStream", cx).await;
    set_message(&editor, r#"{ "payload": "hi" }"#, cx);

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| ended(editor).is_some()).await;
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| ended(editor.read(cx))),
        Some((String::from("OK"), 0))
    );
    assert!(
        cx.debug_bounds(super::GRPC_STREAM_STATUS_SELECTOR)
            .is_some(),
        "the status line is drawn over the Message log"
    );
    let log = cx.read(|cx| editor.read(cx).stream_log().clone());
    let received: Vec<usize> = cx.read(|cx| {
        let store = log.read(cx).store().read(cx);
        let dropped = store.dropped();
        store
            .events()
            .iter()
            .enumerate()
            .filter(|(_, event)| matches!(event, SessionEvent::Received(_)))
            .map(|(offset, _)| dropped + offset)
            .collect()
    });
    assert_eq!(received.len(), 3, "three replies arrived");
    let replies: Vec<String> = cx.read(|cx| {
        log.read(cx)
            .store()
            .read(cx)
            .events()
            .iter()
            .filter_map(|event| match event {
                SessionEvent::Received(message) => match &message.payload {
                    Payload::Inline(bytes) => Some(String::from_utf8_lossy(bytes).to_string()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    });
    for (index, reply) in replies.iter().enumerate() {
        assert!(
            reply.contains(&format!("hi-{index}")),
            "reply {index}: {reply}"
        );
    }
    for (index, seq) in received.iter().enumerate() {
        cx.update(|_window, cx| log.update(cx, |log, cx| log.toggle(*seq, cx)));
        let detail = cx
            .read(|cx| log.read(cx).detail_text(*seq))
            .expect("the row expands");
        assert!(
            detail
                .iter()
                .any(|line| line.contains("Message index") && line.ends_with(&index.to_string())),
            "row {index} shows its message index: {detail:?}"
        );
    }
}

#[gpui::test]
async fn client_stream_send_then_end_stream_shows_response(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = editor_on(&runtime, &server, "ClientStream", cx).await;
    // An empty editor does not block starting a client stream.
    set_message(&editor, "", cx);

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| {
        *editor.stream_phase() == StreamPhase::Open { half_closed: false }
    })
    .await;
    assert!(cx.read(|cx| editor.read(cx).inline_error().is_none()));

    focus_editor(&editor, cx);
    for payload in ["a", "b"] {
        set_message(&editor, &format!(r#"{{ "payload": "{payload}" }}"#), cx);
        cx.dispatch_action(super::SendStreamMessage);
        cx.run_until_parked();
    }
    cx.dispatch_action(super::EndStream);
    wait_until(&editor, cx, |editor, _| ended(editor).is_some()).await;

    assert_eq!(
        cx.read(|cx| ended(editor.read(cx))),
        Some((String::from("OK"), 0))
    );
    let events = cx.read(|cx| editor.read(cx).stream_store().read(cx).events().to_vec());
    let sent = events
        .iter()
        .filter(|event| matches!(event, SessionEvent::Sent(_)))
        .count();
    assert_eq!(sent, 2, "both messages were sent: {events:?}");
    let reply = events
        .iter()
        .find_map(|event| match event {
            SessionEvent::Received(message) => match &message.payload {
                Payload::Inline(bytes) => Some(String::from_utf8_lossy(bytes).to_string()),
                _ => None,
            },
            _ => None,
        })
        .expect("the reply is in the log");
    assert!(
        reply.contains("a,b"),
        "the reply joins the payloads: {reply}"
    );
}

#[gpui::test]
async fn cancel_shows_cancelled_status(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = editor_on(&runtime, &server, "Bidi", cx).await;

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| {
        *editor.stream_phase() == StreamPhase::Open { half_closed: false }
    })
    .await;
    assert!(cx.read(|cx| editor.read(cx).is_invoking()));

    focus_editor(&editor, cx);
    cx.dispatch_action(super::CancelStream);
    wait_until(&editor, cx, |editor, _| ended(editor).is_some()).await;
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| ended(editor.read(cx))),
        Some((String::from("CANCELLED"), 1))
    );
    assert!(!cx.read(|cx| editor.read(cx).is_invoking()));
}

/// An obviously-fake credential the recording must mask.
const TOKEN_CANARY: &str = "grpc-stream-token-canary-not-a-real-secret-9132";

type SharedStore = std::sync::Arc<std::sync::Mutex<storage::LocalStore>>;

/// Records History rows into an in-memory store, as the app's client does.
fn record_history(cx: &mut VisualTestContext) -> SharedStore {
    use gpui::AppContext as _;
    use std::sync::{Arc, Mutex};
    let mut store = storage::LocalStore::open_in_memory().expect("the store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    let transport = http_engine::FakeTransport::new(cx.executor());
    cx.update(|_window, cx| {
        let client = cx.new(|_| http_engine::HttpClient::new(Arc::new(transport)));
        client.update(cx, |client, _| {
            client.set_history(http_engine::HistoryRecorder::new(store.clone(), "grpc-ws"));
        });
        crate::send::set_http_client(client, cx);
    });
    store
}

async fn first_history_row(store: &SharedStore, cx: &mut VisualTestContext) -> (String, String) {
    let executor = cx.executor();
    for _ in 0..200 {
        executor.run_until_parked();
        let rows = store
            .lock()
            .expect("the lock is free")
            .history()
            .search("grpc-ws", "")
            .expect("the rows list");
        if let Some(row) = rows.first() {
            return (row.protocol.to_string(), row.request_json.to_string());
        }
        executor.timer(Duration::from_millis(50)).await;
    }
    panic!("no History row within 10 seconds");
}

/// Wait for the History row to record that the client ended the session.
async fn wait_for_client_ended_row(store: &SharedStore, cx: &mut VisualTestContext) {
    let executor = cx.executor();
    for _ in 0..200 {
        // A dropped entity is released, and its `on_release` finishes the recording,
        // only when the app next flushes its effects. When the stream's last event
        // landed before the tab closed nothing else updates the app, so flush here.
        cx.cx.update(|_cx| {});
        executor.run_until_parked();
        let rows = store
            .lock()
            .expect("the lock is free")
            .history()
            .search("grpc-ws", "")
            .expect("the rows list");
        let ended = rows.first().and_then(|row| {
            row.response_summary_json
                .as_ref()
                .and_then(|summary| summary.get("session"))
                .and_then(|session| session.get("ended"))
                .and_then(|ended| ended.as_str())
                .map(str::to_string)
        });
        if ended.as_deref() == Some("client") {
            return;
        }
        // The session's end travels through the real tokio server and runtime, so the
        // wait is real time: a fake-clock timer would spend the whole budget at once.
        let pause = cx.update(|_window, cx| {
            gpui_tokio::Tokio::spawn(cx, tokio::time::sleep(Duration::from_millis(50)))
        });
        pause.await.expect("the tokio runtime is running");
    }
    panic!("the History row never recorded the client's close");
}

fn grpc_console_entries(cx: &mut VisualTestContext) -> Vec<(String, String)> {
    cx.read(|cx| {
        cx.global::<console::ConsoleStore>()
            .entries()
            .iter()
            .filter(|entry| entry.protocol == "grpc")
            .map(|entry| (entry.raw_request.clone(), entry.raw_response.clone()))
            .collect()
    })
}

async fn open_stream(editor: &Entity<GrpcEditor>, cx: &mut VisualTestContext) {
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(editor, cx, |editor, _| {
        *editor.stream_phase() == StreamPhase::Open { half_closed: false }
    })
    .await;
}

#[gpui::test]
async fn choosing_another_method_cancels_the_live_stream(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = editor_on(&runtime, &server, "Bidi", cx).await;
    open_stream(&editor, cx).await;

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let index = editor
                .methods()
                .iter()
                .position(|each| each.service == "helloworld.Greeter" && each.method == "SayHello")
                .expect("the unary method is listed");
            editor.choose_method(index, window, cx);
        })
    });
    cx.run_until_parked();

    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(
            *editor.stream_phase(),
            StreamPhase::Idle,
            "the status is cleared"
        );
        assert!(!editor.is_invoking(), "Invoke is usable again");
        assert!(!editor.stream_accepts_messages());
        assert!(
            editor.stream.handle.is_none(),
            "Send cannot reach the old stream"
        );
    });
    assert_eq!(grpc_console_entries(cx).len(), 1, "the recording finished");
}

#[gpui::test]
async fn events_ending_without_a_status_fail_the_stream(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = editor_on(&runtime, &server, "Bidi", cx).await;
    open_stream(&editor, cx).await;

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.stream_ended(None, cx)));
    draw_window(cx);

    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(*editor.stream_phase(), StreamPhase::Failed);
        assert!(editor.stream.recording.is_none(), "the recording finished");
        assert!(
            !editor.stream_accepts_messages(),
            "the controls are disabled"
        );
        assert!(!editor.is_invoking());
    });
    assert_eq!(grpc_console_entries(cx).len(), 1);
}

#[gpui::test]
async fn closing_the_tab_mid_stream_finishes_the_recording(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = editor_on(&runtime, &server, "Bidi", cx).await;
    let store = record_history(cx);
    open_stream(&editor, cx).await;

    cx.update(|window, _cx| window.remove_window());
    drop(editor);
    wait_for_client_ended_row(&store, cx).await;
    assert_eq!(
        grpc_console_entries(cx).len(),
        1,
        "one Console entry for the session"
    );
}

#[gpui::test]
async fn bidi_stream_is_recorded_redacted_in_console_history_and_log(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = editor_on(&runtime, &server, "Bidi", cx).await;
    let store = record_history(cx);
    cx.update(|_window, cx| {
        editor.update(cx, |editor, _| {
            editor.draft.auth = Auth::Bearer {
                token: Some(String::from(TOKEN_CANARY)),
                extra: BTreeMap::new(),
            };
        })
    });
    open_stream(&editor, cx).await;

    focus_editor(&editor, cx);
    set_message(
        &editor,
        &format!(r#"{{ "payload": "{TOKEN_CANARY}" }}"#),
        cx,
    );
    cx.dispatch_action(super::SendStreamMessage);
    wait_until(&editor, cx, |editor, cx| {
        editor
            .stream_store()
            .read(cx)
            .events()
            .iter()
            .any(|event| matches!(event, SessionEvent::Received(_)))
    })
    .await;
    cx.dispatch_action(super::EndStream);
    draw_window(cx);
    assert!(
        cx.debug_bounds(super::GRPC_STREAM_CONTROLS_SELECTOR)
            .is_some(),
        "Send and End stream stay, disabled, after End stream"
    );
    wait_until(&editor, cx, |editor, _| ended(editor).is_some()).await;

    let log = cx.read(|cx| format!("{:?}", editor.read(cx).stream_store().read(cx).events()));
    assert!(!log.contains(TOKEN_CANARY), "the Message log is redacted");

    let entries = grpc_console_entries(cx);
    let (raw_request, raw_response) = entries.last().expect("the stream's Console entry");
    assert!(!raw_request.contains(TOKEN_CANARY));
    assert!(!raw_response.contains(TOKEN_CANARY));

    let (protocol, request_json) = first_history_row(&store, cx).await;
    assert_eq!(protocol, "grpc");
    assert!(!request_json.contains(TOKEN_CANARY));
}

#[gpui::test]
async fn cancel_finishes_the_console_entry(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = editor_on(&runtime, &server, "Bidi", cx).await;
    let store = record_history(cx);
    open_stream(&editor, cx).await;

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.cancel_stream(cx)));
    wait_for_client_ended_row(&store, cx).await;
    assert_eq!(
        grpc_console_entries(cx).len(),
        1,
        "one Console entry for the session"
    );
    assert!(cx.read(|cx| editor.read(cx).stream.recording.is_none()));
}
