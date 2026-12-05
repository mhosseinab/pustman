//! The gRPC wire: in the app as `pustman::init_with_store` builds it,
//! `workspace::NewGrpcRequest` opens a gRPC tab whose reflection against grpc_client's
//! test server lists `helloworld.Greeter/SayHello`, and invoking it shows an OK status.
//! The pill reads "0 OK" (code then name, the Figma board's wording).

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use pustman::StoreLocation;
use pustman_actions::workspace::NewGrpcRequest;
use request_editor::grpc_editor::{Descriptors, GrpcEditor};
use ui::test_support::draw_window;
use workspace::Workspace;

/// How long reflection and the unary call may take.
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

/// The app's one window on the full init order over the in-memory store, drawn and
/// active (the `wire_request_editor.rs` shape).
fn boot_app(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::InMemory));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| pustman::StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);
    (workspace, cx)
}

/// Run the app until `done` holds, failing with `what` after [`WAIT`].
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
async fn wire_grpc_reflection_and_unary_ok(cx: &mut TestAppContext) {
    // Reflection and the call cross a real socket on the app's tokio runtime.
    cx.executor().allow_parking();
    let (workspace, cx) = boot_app(cx);
    let handle = cx.read(gpui_tokio::Tokio::handle);
    let server = handle
        .block_on(TestServer::start(Reflection::V1))
        .expect("the gRPC test server starts");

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

    // The new tab puts the cursor in its target field. A new tab defaults to TLS; the
    // explicit `http://` scheme dials the plaintext test server, as a user would.
    cx.simulate_input(&server.url());
    // Typing debounces the reflection load on the app's (fake) clock.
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

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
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
}
