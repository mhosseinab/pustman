//! The gRPC editor (REQ-GRPC-01..05) against `grpc_client`'s in-process test server:
//! reflection fills the method picker with kinds, "Use example message" fills the
//! editor, an invalid message names its field path, and Invoke shows `OK`.

use std::collections::BTreeMap;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{App, AppContext as _, Entity, TestAppContext, VisualTestContext};
use grpc_client::descriptors::MethodKind;
use grpc_client::test_server::{Reflection, TestServer};
use ui::test_support::{draw_window, init_test};

use super::{Descriptors, GrpcEditor};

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
        name: String::from("Greeter"),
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

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    request: GrpcRequest,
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
    let (editor, cx) = cx.add_window_view(|window, cx| GrpcEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

/// Wait for `done`, letting tokio's threads answer in real time.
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
        executor.timer(std::time::Duration::from_millis(50)).await;
    }
    panic!("the condition did not hold within 10 seconds");
}

/// An editor whose descriptors came from the test server's reflection.
async fn loaded<'a>(
    runtime: &tokio::runtime::Runtime,
    server: &TestServer,
    cx: &'a mut TestAppContext,
) -> (Entity<GrpcEditor>, &'a mut VisualTestContext) {
    let (editor, cx) = open_editor(runtime, request(server.address().to_string()), cx);
    wait_until(&editor, cx, |editor, _| {
        !matches!(editor.descriptors(), Descriptors::Loading)
    })
    .await;
    (editor, cx)
}

fn choose(editor: &Entity<GrpcEditor>, service: &str, method: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let index = editor
                .methods()
                .iter()
                .position(|each| each.service == service && each.method == method)
                .expect("the method is listed");
            editor.choose_method(index, window, cx);
        })
    });
}

#[gpui::test]
async fn reflection_fills_method_picker_with_kinds(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = loaded(&runtime, &server, cx).await;

    let listed: Vec<(String, MethodKind)> = cx.read(|cx| {
        editor
            .read(cx)
            .methods()
            .iter()
            .map(|method| (format!("{}/{}", method.service, method.method), method.kind))
            .collect()
    });
    assert_eq!(
        cx.read(|cx| editor.read(cx).descriptors().clone()),
        Descriptors::Loaded
    );
    assert!(listed.contains(&(
        String::from("helloworld.Greeter/SayHello"),
        MethodKind::Unary
    )));
    assert!(listed.contains(&(String::from("streaming.Echo/Bidi"), MethodKind::Bidi)));
    assert!(listed.contains(&(
        String::from("streaming.Echo/ServerStream"),
        MethodKind::ServerStreaming
    )));

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.open_picker(window, cx)));
    draw_window(cx);
    assert!(cx.read(|cx| editor.read(cx).is_picker_open()));
    assert!(
        cx.debug_bounds(super::GRPC_METHOD_PICKER_SELECTOR)
            .is_some(),
        "the picker is drawn"
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).picker_rows_for("hello")),
        1,
        "the search narrows the list to SayHello"
    );
}

#[gpui::test]
async fn generate_example_fills_editor(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = loaded(&runtime, &server, cx).await;

    choose(&editor, "helloworld.Greeter", "SayHello", cx);
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .message_input()
                .update(cx, |area, cx| area.set_text("", cx));
            editor.generate_example(cx);
        })
    });
    draw_window(cx);

    let (text, draft) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.message_input().read(cx).text(),
            editor.draft().message.clone(),
        )
    });
    let value: serde_json::Value = serde_json::from_str(&text).expect("the example is JSON");
    assert!(
        value.get("name").is_some(),
        "the example has HelloRequest's field: {text}"
    );
    assert_eq!(draft, text, "the draft holds the example");
    assert!(cx.read(|cx| editor.read(cx).message_error().is_none()));
}

#[gpui::test]
async fn invalid_message_shows_field_path(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = loaded(&runtime, &server, cx).await;

    choose(&editor, "helloworld.Greeter", "SayHello", cx);
    cx.update(|_window, cx| {
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text("{ \"nmae\": \"world\" }", cx));
    });
    draw_window(cx);

    let path = cx.read(|cx| {
        editor
            .read(cx)
            .message_error()
            .map(|error| error.path.clone())
    });
    assert_eq!(path.as_deref(), Some("nmae"), "the error names the field");
    assert!(
        cx.debug_bounds(super::GRPC_MESSAGE_ERROR_SELECTOR)
            .is_some(),
        "the error shows under the editor"
    );

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    assert!(
        !cx.read(|cx| editor.read(cx).is_invoking()),
        "an invalid message is never sent"
    );
}

#[gpui::test]
async fn invoke_shows_ok_status(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = loaded(&runtime, &server, cx).await;

    choose(&editor, "helloworld.Greeter", "SayHello", cx);
    cx.update(|_window, cx| {
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text("{ \"name\": \"Ada\" }", cx));
    });
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| !editor.is_invoking()).await;
    draw_window(cx);

    let (status, reply, error) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor
                .last_response()
                .map(|response| response.status.code_name),
            editor
                .last_response()
                .and_then(|response| response.message_json.clone()),
            editor.inline_error().map(|error| error.message.clone()),
        )
    });
    assert_eq!(error, None);
    assert_eq!(status, Some("OK"));
    assert!(reply.is_some_and(|reply| reply.contains("Hello Ada")));
    assert!(
        cx.read(|cx| editor
            .read(cx)
            .response_view()
            .read(cx)
            .response()
            .is_some()),
        "the response viewer shows the reply"
    );
}

#[gpui::test]
async fn reflection_unavailable_offers_proto_import(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::Off))
        .expect("the test server starts");
    let (editor, cx) = loaded(&runtime, &server, cx).await;
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| editor.read(cx).descriptors().clone()),
        Descriptors::Failed(String::from(
            "Server reflection not available — import .proto files"
        ))
    );
    assert!(
        cx.debug_bounds(super::GRPC_DESCRIPTOR_ERROR_SELECTOR)
            .is_some()
    );
}

/// A TCP listener that accepts and never answers: it counts dials and notes when the
/// client closes a connection.
struct SilentServer {
    address: std::net::SocketAddr,
    accepted: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    closed: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl SilentServer {
    fn start(runtime: &tokio::runtime::Runtime) -> Self {
        use std::sync::atomic::Ordering;
        use tokio::io::AsyncReadExt as _;
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .expect("the listener binds");
        let address = listener.local_addr().expect("a local address");
        let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let task = runtime.spawn({
            let accepted = accepted.clone();
            let closed = closed.clone();
            async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    accepted.fetch_add(1, Ordering::SeqCst);
                    let closed = closed.clone();
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 1024];
                        while matches!(stream.read(&mut buffer).await, Ok(read) if read > 0) {}
                        closed.fetch_add(1, Ordering::SeqCst);
                    });
                }
            }
        });
        Self {
            address,
            accepted,
            closed,
            task,
        }
    }

    fn accepted(&self) -> usize {
        self.accepted.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn closed(&self) -> usize {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for SilentServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Let real time pass for tokio while the GPUI executor runs.
async fn settle(cx: &mut VisualTestContext, rounds: usize) {
    let executor = cx.executor();
    for _ in 0..rounds {
        executor.advance_clock(std::time::Duration::from_millis(100));
        executor.run_until_parked();
        executor.timer(std::time::Duration::from_millis(50)).await;
    }
}

async fn settle_until(cx: &mut VisualTestContext, done: impl Fn() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        settle(cx, 1).await;
    }
    panic!("the condition did not hold within 10 seconds");
}

fn set_target(editor: &Entity<GrpcEditor>, target: &str, cx: &mut VisualTestContext) {
    cx.update(|_window, cx| {
        let input = editor.read(cx).target_input().clone();
        input.update(cx, |input, cx| input.set_text(target, cx));
    });
}

#[gpui::test]
async fn grpc_rapid_target_edits_dial_only_once(cx: &mut TestAppContext) {
    let runtime = runtime();
    let silent = SilentServer::start(&runtime);
    let (editor, cx) = open_editor(&runtime, request(String::new()), cx);

    for target in [
        format!("{}", silent.address),
        format!("http://{}", silent.address),
        format!("grpc://{}", silent.address),
    ] {
        set_target(&editor, &target, cx);
        cx.run_until_parked();
    }
    assert_eq!(silent.accepted(), 0, "nothing dials while typing goes on");
    settle_until(cx, || silent.accepted() >= 1).await;
    settle(cx, 10).await;
    assert_eq!(silent.accepted(), 1, "only the settled target is dialed");
}

#[gpui::test]
async fn grpc_invoke_after_target_change_never_reaches_old_server(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let silent = SilentServer::start(&runtime);
    let (editor, cx) = loaded(&runtime, &server, cx).await;
    choose(&editor, "helloworld.Greeter", "SayHello", cx);

    set_target(&editor, &silent.address.to_string(), cx);
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));

    let (invoking, methods, error) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.is_invoking(),
            editor.methods().len(),
            editor.inline_error().map(|error| error.message.clone()),
        )
    });
    assert!(
        !invoking,
        "no call goes out with the old server's definitions"
    );
    assert_eq!(methods, 0, "the old definitions are gone");
    assert!(error.is_some(), "the user is told why nothing was sent");
}

/// An obviously-fake credential the recording must mask.
const TOKEN_CANARY: &str = "grpc-token-canary-not-a-real-secret-4471";

#[gpui::test]
async fn grpc_reply_echoing_the_token_is_recorded_redacted(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};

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
    let mut grpc = request(server.address().to_string());
    grpc.auth = Auth::Bearer {
        token: Some(String::from(TOKEN_CANARY)),
        extra: BTreeMap::new(),
    };
    let (editor, cx) = open_editor(&runtime, grpc, cx);
    cx.update(|_window, cx| crate::send::set_http_client(client.clone(), cx));
    wait_until(&editor, cx, |editor, _| {
        matches!(editor.descriptors(), Descriptors::Loaded)
    })
    .await;
    choose(&editor, "helloworld.Greeter", "SayHello", cx);
    cx.update(|_window, cx| {
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| {
            area.set_text(&format!("{{ \"name\": \"{TOKEN_CANARY}\" }}"), cx)
        });
    });
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| !editor.is_invoking()).await;
    let reply = cx.read(|cx| {
        editor
            .read(cx)
            .last_response()
            .and_then(|response| response.message_json.clone())
    });
    assert!(
        reply.is_some_and(|reply| reply.contains(TOKEN_CANARY)),
        "the server echoed the token"
    );

    let entries = cx.read(|cx| cx.global::<console::ConsoleStore>().entries().clone());
    let entry = entries.back().expect("the call's Console entry");
    assert_eq!(entry.protocol, "grpc");
    assert!(!entry.raw_request.contains(TOKEN_CANARY));
    assert!(!entry.raw_response.contains(TOKEN_CANARY));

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
        settle(cx, 1).await;
    }
    let row = rows.first().expect("the call's History row");
    assert_eq!(row.protocol, "grpc", "History records the call as gRPC");
    assert!(!row.request_json.to_string().contains(TOKEN_CANARY));
}

#[gpui::test]
async fn grpc_escape_closes_picker_and_focuses_trigger(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = loaded(&runtime, &server, cx).await;
    cx.update(|_window, cx| {
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(problems.is_empty(), "{problems:?}");
    });
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.open_picker(window, cx)));
    draw_window(cx);

    let picker = cx
        .debug_bounds(super::GRPC_METHOD_PICKER_SELECTOR)
        .expect("the picker is drawn");
    let example = cx
        .debug_bounds(super::GRPC_USE_EXAMPLE_SELECTOR)
        .expect("the example control is drawn");
    assert!(
        !picker.intersects(&example),
        "the picker leaves \"Use example message\" uncovered: {picker:?} vs {example:?}"
    );

    cx.simulate_keystrokes("escape");
    draw_window(cx);
    assert!(!cx.read(|cx| editor.read(cx).is_picker_open()));
    let focused = cx.update(|window, cx| editor.read(cx).picker_focus.is_focused(window));
    assert!(focused, "focus returns to the trigger");
}

#[gpui::test]
async fn grpc_cancel_aborts_the_call_in_flight(cx: &mut TestAppContext) {
    let runtime = runtime();
    let silent = SilentServer::start(&runtime);
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../grpc_client/tests/fixtures/protos");
    let mut grpc = request(silent.address.to_string());
    grpc.descriptor_source = DescriptorSource::ProtoFiles {
        files: vec![
            fixtures
                .join("helloworld.proto")
                .to_string_lossy()
                .into_owned(),
        ],
        import_paths: Vec::new(),
        extra: BTreeMap::new(),
    };
    let (editor, cx) = open_editor(&runtime, grpc, cx);
    wait_until(&editor, cx, |editor, _| {
        !matches!(editor.descriptors(), Descriptors::Loading)
    })
    .await;
    assert_eq!(
        cx.read(|cx| editor.read(cx).descriptors().clone()),
        Descriptors::Loaded
    );
    choose(&editor, "helloworld.Greeter", "SayHello", cx);
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    settle_until(cx, || silent.accepted() >= 1).await;
    assert!(cx.read(|cx| editor.read(cx).is_invoking()));
    assert_eq!(silent.closed(), 0, "the call is waiting on the server");

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.cancel(cx)));
    assert!(!cx.read(|cx| editor.read(cx).is_invoking()));
    settle_until(cx, || silent.closed() >= 1).await;
}
