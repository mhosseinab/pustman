//! The transport setting: it survives a `.grpc.json` round trip, gRPC-Web
//! refuses client-streaming methods with a reason on the Invoke tooltip, and Invoke goes
//! over gRPC-Web when chosen — proven by a gateway that only speaks it over HTTP/1.1.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId, Request};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{App, Entity, Modifiers, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tonic::body::Body;
use tonic::codegen::{Service, StdError, http};
use tonic::transport::server::TcpIncoming;
use tonic::transport::{Channel, Server};
use tonic_web::GrpcWebLayer;
use ui::components::tooltip::TOOLTIP_SELECTOR;
use ui::test_support::{draw_window, init_test};
use workspace_store::{Item, ItemBody, open, save_item};

use super::GrpcTransport;
use crate::grpc_editor::{Descriptors, GRPC_INVOKE_SELECTOR, GrpcEditor};

/// Longer than GPUI's tooltip show delay (500 ms).
const PAST_TOOLTIP_DELAY: Duration = Duration::from_millis(600);

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../grpc_client/tests/fixtures")
}

fn request(target: String, descriptor_source: DescriptorSource) -> GrpcRequest {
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
        descriptor_source,
        extra: BTreeMap::new(),
    }
}

fn proto_source() -> DescriptorSource {
    DescriptorSource::ProtoFiles {
        files: vec![
            fixtures()
                .join("protos/helloworld.proto")
                .to_string_lossy()
                .into_owned(),
            fixtures()
                .join("protos/streaming.proto")
                .to_string_lossy()
                .into_owned(),
        ],
        import_paths: vec![
            fixtures().join("protos").to_string_lossy().into_owned(),
            fixtures().join("include").to_string_lossy().into_owned(),
        ],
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

/// Forwards every call to the backend over HTTP/2, recording the HTTP version each
/// request arrived with (plaintext gRPC-Web is HTTP/1.1, native gRPC is HTTP/2).
#[derive(Clone)]
struct Gateway {
    backend: Channel,
    versions: Arc<Mutex<Vec<http::Version>>>,
}

impl Service<http::Request<Body>> for Gateway {
    type Response = http::Response<Body>;
    type Error = StdError;
    type Future = BoxFuture<'static, Result<http::Response<Body>, StdError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), StdError>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        self.versions
            .lock()
            .expect("versions lock")
            .push(request.version());
        *request.version_mut() = http::Version::HTTP_2;
        let mut backend = self.backend.clone();
        async move {
            std::future::poll_fn(|cx| backend.poll_ready(cx)).await?;
            backend.call(request).await.map_err(StdError::from)
        }
        .boxed()
    }
}

struct WebServer {
    address: std::net::SocketAddr,
    versions: Arc<Mutex<Vec<http::Version>>>,
    _backend: TestServer,
    task: JoinHandle<()>,
}

impl Drop for WebServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The test server behind `GrpcWebLayer`, HTTP/1.1 accepted.
async fn web_server() -> WebServer {
    let backend = TestServer::start(Reflection::Off)
        .await
        .expect("the backend starts");
    let channel = tonic::transport::Endpoint::from_shared(backend.url())
        .expect("backend url")
        .connect()
        .await
        .expect("the backend connects");
    let versions = Arc::new(Mutex::new(Vec::new()));
    let gateway = Gateway {
        backend: channel,
        versions: versions.clone(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let task = tokio::spawn(async move {
        if let Err(error) = Server::builder()
            .accept_http1(true)
            .layer(GrpcWebLayer::new())
            .serve_with_incoming(gateway, TcpIncoming::from(listener))
            .await
        {
            log::error!("grpc-web test server stopped: {error}");
        }
    });
    WebServer {
        address,
        versions,
        _backend: backend,
        task,
    }
}

#[gpui::test]
async fn transport_setting_round_trips_in_grpc_json(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (editor, cx) = open_editor(&runtime, request(String::new(), proto_source()), cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).transport()),
        GrpcTransport::Http2,
        "a new request calls over HTTP/2"
    );
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_transport(GrpcTransport::GrpcWeb, cx)
        })
    });
    let draft = cx.read(|cx| editor.read(cx).draft().clone());

    let root = tempfile::tempdir().expect("a temp dir");
    let workspace = Item {
        body: ItemBody::Workspace(api_model::Workspace {
            id: ItemId::new(),
            name: String::from("Transport"),
            format_version: String::from(workspace_store::FORMAT_VERSION),
            extra: BTreeMap::new(),
        }),
        dir: PathBuf::new(),
        path: None,
    };
    save_item(root.path(), &workspace).expect("the workspace file writes");
    let written = save_item(
        root.path(),
        &Item {
            body: ItemBody::Request(Request::Grpc(draft.clone())),
            dir: PathBuf::from("collections"),
            path: None,
        },
    )
    .expect("the request writes");
    assert!(
        written.to_string_lossy().ends_with(".grpc.json"),
        "a gRPC request saves as .grpc.json"
    );
    let text = std::fs::read_to_string(root.path().join(&written)).expect("the file reads");
    assert!(
        text.contains("\"transport\": \"grpc-web\""),
        "the file names the transport: {text}"
    );

    let snapshot = open(root.path()).expect("the workspace opens");
    let Some(Item {
        body: ItemBody::Request(Request::Grpc(reopened)),
        ..
    }) = snapshot.items.get(&draft.id)
    else {
        panic!("the gRPC request reads back");
    };
    assert_eq!(GrpcTransport::of(reopened), GrpcTransport::GrpcWeb);

    let mut back = reopened.clone();
    GrpcTransport::Http2.apply(&mut back);
    assert!(
        !back.extra.contains_key(super::TRANSPORT_KEY),
        "HTTP/2, the default, is saved as no key"
    );
}

#[gpui::test]
async fn client_streaming_disabled_under_grpc_web_with_tooltip(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (editor, cx) = open_editor(
        &runtime,
        request(String::from("127.0.0.1:1"), proto_source()),
        cx,
    );
    wait_until(&editor, cx, |editor, _| {
        matches!(editor.descriptors(), Descriptors::Loaded)
    })
    .await;
    choose(&editor, "streaming.Echo", "ClientStream", cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).invoke_refusal()),
        None,
        "HTTP/2 carries client streams"
    );
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_transport(GrpcTransport::GrpcWeb, cx)
        })
    });
    let reason = cx
        .read(|cx| editor.read(cx).invoke_refusal())
        .expect("gRPC-Web refuses a client-streaming method");
    assert!(reason.contains("gRPC-Web cannot stream messages from the client"));

    draw_window(cx);
    let invoke = cx
        .debug_bounds(GRPC_INVOKE_SELECTOR)
        .expect("the Invoke button rendered");
    cx.simulate_mouse_move(invoke.center(), None, Modifiers::none());
    draw_window(cx);
    cx.executor().advance_clock(PAST_TOOLTIP_DELAY);
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(TOOLTIP_SELECTOR).is_some(),
        "the disabled Invoke button explains why on hover"
    );

    // The keyboard path (Send) gets the same reason inline, and nothing starts.
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    let (error, invoking) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.inline_error().map(|error| error.message.clone()),
            editor.is_invoking(),
        )
    });
    assert_eq!(error.as_deref(), Some(reason));
    assert!(!invoking);

    choose(&editor, "streaming.Echo", "ServerStream", cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).invoke_refusal()),
        None,
        "gRPC-Web carries server streams"
    );
}

#[gpui::test]
async fn invoke_uses_grpc_web_when_selected(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime.block_on(web_server());
    let (editor, cx) = open_editor(
        &runtime,
        request(server.address.to_string(), proto_source()),
        cx,
    );
    wait_until(&editor, cx, |editor, _| {
        matches!(editor.descriptors(), Descriptors::Loaded)
    })
    .await;
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_transport(GrpcTransport::GrpcWeb, cx)
        })
    });
    choose(&editor, "helloworld.Greeter", "SayHello", cx);
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.generate_example(cx);
            editor.invoke(cx);
        })
    });
    wait_until(&editor, cx, |editor, _| !editor.is_invoking()).await;

    let (error, status) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.inline_error().map(|error| error.message.clone()),
            editor
                .last_response()
                .map(|response| (response.status.code, response.status.code_name)),
        )
    });
    assert_eq!(error, None);
    assert_eq!(status, Some((0, "OK")));
    let versions = server.versions.lock().expect("versions lock").clone();
    assert_eq!(
        versions,
        vec![http::Version::HTTP_11],
        "the one call arrived as gRPC-Web over HTTP/1.1"
    );
}
