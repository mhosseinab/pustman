//! Streaming gRPC calls resolve `{{variables}}` the way unary Invoke does: the
//! target, metadata and message resolve against the tab's scopes, an unset secret stops
//! the call before anything is dialed, and the History row carries the service, method
//! and installation key — never the message.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId, KeyValue, Variable, VariableKind};
use gpui::{App, AppContext as _, Entity, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::grpc_streaming::StreamPhase;
use super::{Descriptors, GrpcEditor};

const INSTALLATION: &str = "installation-streaming-vars";
const MESSAGE_CANARY: &str = "stream-message-canary-not-a-secret";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

fn variable(key: &str, value: Option<&str>, kind: VariableKind) -> Variable {
    Variable {
        key: key.to_string(),
        value: value.map(str::to_string),
        kind,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn request(target: &str, metadata: Vec<KeyValue>) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        target: target.to_string(),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata,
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

/// A tab whose target is `{{host}}`, resolved against `scopes`, with
/// `streaming.Echo/ServerStream` chosen and `message` typed.
async fn server_stream_tab<'a>(
    runtime: &tokio::runtime::Runtime,
    scopes: ScopeStack,
    metadata: Vec<KeyValue>,
    message: &str,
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
    let draft = request("{{host}}", metadata);
    let (editor, cx) = cx.add_window_view(move |window, cx| GrpcEditor::new(draft, window, cx));
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.set_scopes(scopes, cx)));
    draw_window(cx);
    wait_until(&editor, cx, |editor, _| {
        matches!(editor.descriptors(), Descriptors::Loaded)
    })
    .await;
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let index = editor
                .methods()
                .iter()
                .position(|each| each.service == "streaming.Echo" && each.method == "ServerStream")
                .expect("the method is listed");
            editor.choose_method(index, window, cx);
        })
    });
    cx.update(|_window, cx| {
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text(message, cx));
    });
    cx.run_until_parked();
    (editor, cx)
}

fn host_scopes(address: &str, extra: Vec<Variable>) -> ScopeStack {
    let mut variables = vec![variable("host", Some(address), VariableKind::Default)];
    variables.extend(extra);
    let mut scopes = ScopeStack::new();
    scopes.push(ScopeKind::Environment, variables);
    scopes
}

fn ended_ok(editor: &GrpcEditor) -> bool {
    matches!(editor.stream_phase(), StreamPhase::Ended(status) if status.code == 0)
}

#[gpui::test]
async fn test_a_server_stream_resolves_the_target_variable(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let scopes = host_scopes(&server.address().to_string(), Vec::new());
    let (editor, cx) =
        server_stream_tab(&runtime, scopes, Vec::new(), r#"{ "payload": "hi" }"#, cx).await;

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| {
        !matches!(
            editor.stream_phase(),
            StreamPhase::Starting | StreamPhase::Open { .. }
        )
    })
    .await;

    assert!(
        cx.read(|cx| ended_ok(editor.read(cx))),
        "the stream dialed the resolved target and ended OK, not {:?}",
        cx.read(|cx| editor.read(cx).stream_phase().clone())
    );
}

#[gpui::test]
async fn test_an_unset_secret_blocks_a_stream(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let scopes = host_scopes(
        &server.address().to_string(),
        vec![variable("token", None, VariableKind::Secret)],
    );
    // In the message, not the metadata: reflection dials with the metadata, so a
    // secret there would stop the method list from loading at all.
    let (editor, cx) = server_stream_tab(
        &runtime,
        scopes,
        Vec::new(),
        r#"{ "payload": "{{token}}" }"#,
        cx,
    )
    .await;

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| editor.inline_error().is_some()).await;

    let phase = cx.read(|cx| editor.read(cx).stream_phase().clone());
    assert_eq!(phase, StreamPhase::Idle, "nothing was dialed");
    let log = cx.read(|cx| editor.read(cx).stream_log().clone());
    assert_eq!(
        cx.read(|cx| log.read(cx).store().read(cx).len()),
        0,
        "the Message log saw no event"
    );
}

#[gpui::test]
async fn test_the_stream_history_row_records_service_and_method(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let mut store = storage::LocalStore::open_in_memory().expect("the store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    let transport = http_engine::FakeTransport::new(cx.executor());
    let client = cx.new(|_| http_engine::HttpClient::new(Arc::new(transport)));
    client.update(cx, |client, _| {
        client.set_history(http_engine::HistoryRecorder::new(store.clone(), "grpc-ws"));
    });
    let scopes = host_scopes(&server.address().to_string(), Vec::new());
    let message = format!(r#"{{ "payload": "{MESSAGE_CANARY}" }}"#);
    let (editor, cx) = server_stream_tab(&runtime, scopes, Vec::new(), &message, cx).await;
    cx.update(|_window, cx| {
        crate::send::set_http_client(client.clone(), cx);
        editor.update(cx, |editor, _cx| {
            editor.bind_installation_key(Some(String::from(INSTALLATION)))
        });
    });

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| ended_ok(editor)).await;

    let mut rows = Vec::new();
    for _ in 0..100 {
        rows = store
            .lock()
            .expect("the lock is free")
            .history()
            .search("grpc-ws", "")
            .expect("the rows list");
        if !rows.is_empty() {
            break;
        }
        cx.executor().run_until_parked();
        cx.executor().timer(Duration::from_millis(50)).await;
    }
    let row = rows.first().expect("the stream's History row");
    assert_eq!(row.protocol, "grpc");
    let recorded = row.request_json.to_string();
    assert!(
        recorded.contains("streaming.Echo"),
        "the service: {recorded}"
    );
    assert!(recorded.contains("ServerStream"), "the method: {recorded}");
    assert!(
        !recorded.contains(MESSAGE_CANARY),
        "History never keeps the message"
    );
    let keys = store
        .lock()
        .expect("the lock is free")
        .history()
        .installation_keys("grpc-ws", "")
        .expect("the keys list");
    assert_eq!(
        row.id.and_then(|id| keys.get(&id)).map(String::as_str),
        Some(INSTALLATION)
    );
}
