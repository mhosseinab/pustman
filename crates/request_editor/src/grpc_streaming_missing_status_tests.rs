//! A server stream whose server ends the HTTP/2 response without a `grpc-status`
//! trailer — what a proxy or load balancer cutting the stream short looks like — is never
//! reported as a successful call. Driven against a real in-process HTTP/2 server.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::task::{Context, Poll};
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{App, Entity, TestAppContext, VisualTestContext};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tonic::body::Body;
use tonic::codegen::{Service, http};
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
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

/// Answers every call with HTTP 200 and `application/grpc`, then ends the stream with
/// no trailers at all.
#[derive(Clone)]
struct NoStatusRouter;

impl Service<http::Request<Body>> for NoStatusRouter {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = BoxFuture<'static, Result<http::Response<Body>, Infallible>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _request: http::Request<Body>) -> Self::Future {
        let mut response = http::Response::new(Body::empty());
        response.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/grpc"),
        );
        futures::future::ready(Ok(response)).boxed()
    }
}

struct NoStatusServer {
    address: std::net::SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for NoStatusServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn no_status_server(runtime: &tokio::runtime::Runtime) -> NoStatusServer {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("a loopback port");
    let address = listener.local_addr().expect("a bound address");
    let task = runtime.spawn(async move {
        if let Err(error) = Server::builder()
            .serve_with_incoming(NoStatusRouter, TcpIncoming::from(listener))
            .await
        {
            log::error!("the no-status test server stopped: {error}");
        }
    });
    NoStatusServer { address, task }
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
    let state = cx.read(|cx| {
        let editor = editor.read(cx);
        format!(
            "descriptors {:?}, phase {:?}, error {:?}",
            editor.descriptors(),
            editor.stream_phase(),
            editor.inline_error().map(|error| error.message.clone())
        )
    });
    panic!("the condition did not hold within 10 seconds: {state}");
}

#[gpui::test]
async fn test_a_server_stream_ending_without_grpc_status_is_not_reported_as_ok(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let server = no_status_server(&runtime);
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../grpc_client/tests/fixtures");
    let request = GrpcRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        target: server.address.to_string(),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: DescriptorSource::ProtoFiles {
            files: vec![
                fixtures
                    .join("protos/streaming.proto")
                    .to_string_lossy()
                    .into_owned(),
            ],
            import_paths: ["protos", "include"]
                .map(|dir| fixtures.join(dir).to_string_lossy().into_owned())
                .to_vec(),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| GrpcEditor::new(request, window, cx));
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
                .expect("ServerStream is listed");
            editor.choose_method(index, window, cx);
        });
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text(r#"{ "payload": "hi" }"#, cx));
    });
    cx.run_until_parked();

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_until(&editor, cx, |editor, _| {
        matches!(
            editor.stream_phase(),
            StreamPhase::Ended(_) | StreamPhase::Failed
        )
    })
    .await;
    draw_window(cx);

    let phase = cx.read(|cx| editor.read(cx).stream_phase().clone());
    // tonic reads a missing trailer on an HTTP 200 stream as UNKNOWN (grpc-go does the
    // same), and `grpc_client` closes the session with that status — so the call ends
    // with a non-OK status naming the protocol error rather than as `Failed`.
    let StreamPhase::Ended(status) = phase else {
        panic!("the stream ends with the status the client inferred, got {phase:?}");
    };
    assert_eq!(status.code_name, "UNKNOWN", "never reported as OK");
    assert_ne!(status.code, 0);
    assert!(
        status.message.contains("grpc-status"),
        "the status says the grpc-status trailer was missing: {}",
        status.message
    );
    assert!(
        !cx.read(|cx| editor.read(cx).stream_accepts_messages()),
        "the ended stream takes no more messages"
    );
}
