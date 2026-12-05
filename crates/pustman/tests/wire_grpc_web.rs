//! The gRPC-Web wire: in the app as `pustman::init_with_store` builds it, a gRPC
//! tab pointed at grpc_client's test server behind tonic-web's `GrpcWebLayer` reflects
//! its methods (native gRPC passes the layer untouched), and with Transport set to
//! gRPC-Web, invoking SayHello goes out as gRPC-Web over HTTP/1.1 and shows "0 OK".

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{Entity, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use pustman::StoreLocation;
use pustman_actions::workspace::NewGrpcRequest;
use request_editor::grpc_editor::{Descriptors, GrpcEditor};
use request_editor::grpc_transport::GrpcTransport;
use tonic::body::Body;
use tonic::codegen::{Service, StdError, http};
use tonic::transport::server::TcpIncoming;
use tonic::transport::{Channel, Server};
use tonic_web::GrpcWebLayer;
use ui::test_support::draw_window;
use workspace::Workspace;

const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

type Versions = Arc<Mutex<Vec<(String, http::Version)>>>;

/// Forwards every call to the backend over HTTP/2, recording each call's path and the
/// HTTP version it arrived with.
#[derive(Clone)]
struct Gateway {
    backend: Channel,
    versions: Versions,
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
            .push((request.uri().path().to_string(), request.version()));
        *request.version_mut() = http::Version::HTTP_2;
        let mut backend = self.backend.clone();
        async move {
            std::future::poll_fn(|cx| backend.poll_ready(cx)).await?;
            backend.call(request).await.map_err(StdError::from)
        }
        .boxed()
    }
}

fn boot_app(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::InMemory));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| pustman::StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);
    (workspace, cx)
}

async fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let mut waited = Duration::ZERO;
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(waited < WAIT, "{what}");
        cx.executor().timer(POLL).await;
        waited += POLL;
    }
}

#[gpui::test]
async fn wire_grpc_web_unary_ok(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (workspace, cx) = boot_app(cx);
    let handle = cx.read(gpui_tokio::Tokio::handle);
    let versions: Versions = Arc::new(Mutex::new(Vec::new()));
    let (address, _backend, gateway_task) = handle.block_on({
        let versions = versions.clone();
        async move {
            let backend = TestServer::start(Reflection::V1)
                .await
                .expect("the gRPC test server starts");
            let channel = tonic::transport::Endpoint::from_shared(backend.url())
                .expect("backend url")
                .connect()
                .await
                .expect("the backend connects");
            let gateway = Gateway {
                backend: channel,
                versions,
            };
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind");
            let address = listener.local_addr().expect("address");
            let task = tokio::spawn(async move {
                let served = Server::builder()
                    .accept_http1(true)
                    .layer(GrpcWebLayer::new())
                    .serve_with_incoming(gateway, TcpIncoming::from(listener))
                    .await;
                assert!(served.is_ok(), "grpc-web gateway stopped: {served:?}");
            });
            (address, backend, task)
        }
    });

    cx.dispatch_action(NewGrpcRequest);
    cx.run_until_parked();
    draw_window(cx);
    let editor = cx
        .read(|cx| {
            workspace
                .read(cx)
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<GrpcEditor>().ok())
        })
        .expect("NewGrpcRequest opens a gRPC tab in the center pane");

    cx.simulate_input(&format!("http://{address}"));
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until(cx, "reflection never listed the server's methods", |cx| {
        cx.read(|cx| matches!(editor.read(cx).descriptors(), Descriptors::Loaded))
    })
    .await;
    let index = cx
        .read(|cx| {
            editor.read(cx).methods().iter().position(|method| {
                method.service == "helloworld.Greeter" && method.method == "SayHello"
            })
        })
        .expect("reflection lists helloworld.Greeter/SayHello");
    versions.lock().expect("versions lock").clear();

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_transport(GrpcTransport::GrpcWeb, cx);
            editor.choose_method(index, window, cx);
            editor.generate_example(cx);
            editor.invoke(cx);
        })
    });
    wait_until(cx, "the SayHello call never finished", |cx| {
        cx.read(|cx| !editor.read(cx).is_invoking())
    })
    .await;
    draw_window(cx);

    let (error, status) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.inline_error().map(|error| error.message.clone()),
            editor
                .last_response()
                .map(|response| (response.status.code, response.status.code_name)),
        )
    });
    assert_eq!(error, None, "the call shows no inline error");
    assert_eq!(status, Some((0, "OK")), "SayHello answers OK");
    assert!(
        cx.debug_bounds("status-pill-0 OK").is_some(),
        "the response viewer's status pill reads \"0 OK\""
    );
    assert_eq!(
        versions.lock().expect("versions lock").clone(),
        vec![(
            String::from("/helloworld.Greeter/SayHello"),
            http::Version::HTTP_11
        )],
        "the call went out as gRPC-Web over HTTP/1.1"
    );
    gateway_task.abort();
}
