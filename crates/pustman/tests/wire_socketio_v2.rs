//! The Socket.IO v2 wire: in the app as `pustman::init_with_store` builds it, a
//! Socket.IO tab set to v2 connects to the legacy Engine.IO 3 test server, emits with an
//! ack and shows the acknowledged reply.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::time::Duration;

use api_model::{ProtocolFields, SessionEvent};
use gpui::{Entity, TestAppContext, VisualTestContext};
use pustman::StoreLocation;
use pustman_actions::workspace::NewSocketIoRequest;
use request_editor::socketio_editor::SocketIoEditor;
use request_editor::websocket_editor::{ComposerKind, ConnectionState};
use ui::test_support::draw_window;
use websocket_client::socketio_test_server_legacy::{LegacyOptions, TestLegacySocketIoServer};
use websocket_client::socketio_version::SocketIoVersion;
use workspace::Workspace;

const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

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
async fn wire_socketio_v2_emit_and_ack(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (workspace, cx) = boot_app(cx);
    let handle = cx.read(gpui_tokio::Tokio::handle);
    let server = TestLegacySocketIoServer::start(
        &handle,
        LegacyOptions {
            auto_join_root: true,
            ..LegacyOptions::default()
        },
    )
    .expect("the legacy server binds a loopback port");

    cx.dispatch_action(NewSocketIoRequest);
    cx.run_until_parked();
    draw_window(cx);
    let editor = cx
        .read(|cx| {
            workspace
                .read(cx)
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<SocketIoEditor>().ok())
        })
        .expect("NewSocketIoRequest opens a Socket.IO tab");

    // The new tab puts the cursor in its URL field.
    cx.simulate_input(&server.url());
    cx.run_until_parked();
    cx.update(|_window, cx| {
        let bar = editor.read(cx).version_bar().clone();
        bar.update(cx, |bar, cx| bar.set_selected(0, cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| editor.read(cx).version()), SocketIoVersion::V2);
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    wait_until(
        cx,
        "the v2 tab never connected to the legacy server",
        |cx| cx.read(|cx| matches!(editor.read(cx).state(), ConnectionState::Connected { .. })),
    )
    .await;
    assert!(
        server.queries().iter().any(|query| query.contains("EIO=3")),
        "v2 speaks Engine.IO 3: {:?}",
        server.queries()
    );

    cx.update(|_window, cx| {
        let (event_input, argument) = {
            let editor = editor.read(cx);
            (
                editor.event_input().clone(),
                editor.arguments().first().map(|each| each.input().clone()),
            )
        };
        event_input.update(cx, |input, cx| input.set_text("ping-v2", cx));
        if let Some(argument) = argument {
            argument.update(cx, |input, cx| input.set_text("{\"n\":1}", cx));
        }
        editor.update(cx, |editor, cx| {
            editor.set_argument_kind(0, ComposerKind::Json, cx);
            editor.set_ack(true, cx);
            editor.emit(cx);
        });
    });
    wait_until(cx, "the server's ack never reached the log", |cx| {
        cx.read(|cx| {
            editor
                .read(cx)
                .store()
                .read(cx)
                .events()
                .iter()
                .any(|event| {
                    matches!(event, SessionEvent::Received(message)
                    if matches!(&message.fields, ProtocolFields::SocketIo { ack_id: Some(_), .. })
                        && String::from_utf8_lossy(message.payload.bytes()).contains("\"n\""))
                })
        })
    })
    .await;
    draw_window(cx);
    assert!(
        server.texts().iter().any(|text| text.contains("ping-v2")),
        "the emit crossed the wire: {:?}",
        server.texts()
    );
}
