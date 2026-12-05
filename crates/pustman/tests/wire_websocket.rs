//! The WebSocket wire: in the app as `pustman::init_with_store` builds it,
//! `workspace::NewWebSocketRequest` opens a WebSocket tab that connects to a loopback echo
//! server on the app's tokio runtime and logs the echoed message (REQ-WS-01..03), and
//! `workspace::NewSocketIoRequest` opens a Socket.IO tab.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::time::Duration;

use api_model::{ProtocolFields, SessionEvent};
use gpui::{Entity, TestAppContext, VisualTestContext};
use pustman::StoreLocation;
use pustman_actions::workspace::{NewSocketIoRequest, NewWebSocketRequest};
use request_editor::socketio_editor::SocketIoEditor;
use request_editor::websocket_editor::{ConnectionState, WebSocketEditor};
use ui::test_support::draw_window;
use websocket_client::test_echo_server::TestEchoServer;
use workspace::Workspace;

/// How long the loopback connect and echo may take.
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

fn active_item<T: 'static>(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<T>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .and_then(|item| item.to_any_view().downcast::<T>().ok())
    })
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
async fn wire_websocket_echo_and_socketio_tab(cx: &mut TestAppContext) {
    // Frames cross a real socket on the app's tokio runtime: the scheduler may park for
    // their wake-ups (the `gpui-testing` skill's real-IO mode).
    cx.executor().allow_parking();
    let (workspace, cx) = boot_app(cx);
    let handle = cx.read(gpui_tokio::Tokio::handle);
    let server = TestEchoServer::start(&handle).expect("the echo server binds a loopback port");

    cx.dispatch_action(NewWebSocketRequest);
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_item::<WebSocketEditor>(&workspace, cx)
        .expect("NewWebSocketRequest opens a WebSocket tab in the center pane (REQ-WS-01)");

    // The new tab puts the cursor in its URL field.
    cx.simulate_input(&server.url("/"));
    cx.run_until_parked();
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    wait_until(
        cx,
        "the WebSocket tab never connected to the echo server",
        |cx| cx.read(|cx| matches!(editor.read(cx).state(), ConnectionState::Connected { .. })),
    )
    .await;

    cx.update(|_window, cx| {
        let composer = editor.read(cx).composer_input().clone();
        composer.update(cx, |area, cx| area.set_text("hello", cx));
        editor.update(cx, |editor, cx| editor.send_message(cx));
    });
    wait_until(
        cx,
        "the echoed \"hello\" never reached the Message log",
        |cx| {
            cx.read(|cx| {
                editor
                    .read(cx)
                    .store()
                    .read(cx)
                    .events()
                    .iter()
                    .any(|event| {
                        matches!(
                            event,
                            SessionEvent::Received(message)
                                if message.payload.bytes() == b"hello"
                                    && matches!(message.fields, ProtocolFields::WebSocket { .. })
                        )
                    })
            })
        },
    )
    .await;
    draw_window(cx);
    assert_eq!(
        server.upgrades().len(),
        1,
        "the tab connected to the echo server exactly once"
    );

    cx.dispatch_action(NewSocketIoRequest);
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        active_item::<SocketIoEditor>(&workspace, cx).is_some(),
        "NewSocketIoRequest opens a Socket.IO tab in the center pane (REQ-SIO-01)"
    );
}
