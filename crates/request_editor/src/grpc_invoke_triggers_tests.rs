//! The two ways a user invokes a unary gRPC method — clicking Invoke and pressing the
//! Send keystroke — each make exactly one call against `grpc_client`'s in-process test
//! server. Every other gRPC test calls `GrpcEditor::invoke` directly.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{App, Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use pustman_actions::request::Send;
use ui::test_support::{draw_window, init_test};

use super::{Descriptors, GRPC_INVOKE_SELECTOR, GrpcEditor};
use crate::REQUEST_EDITOR_CONTEXT;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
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
        executor.timer(Duration::from_millis(50)).await;
    }
    panic!("the condition did not hold within 10 seconds");
}

/// An editor on the test server, its definitions loaded by reflection and
/// `helloworld.Greeter/SayHello` chosen with a valid message.
async fn ready_to_invoke<'a>(
    runtime: &tokio::runtime::Runtime,
    server: &TestServer,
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
        cx.bind_keys([gpui::KeyBinding::new(
            "ctrl-enter",
            Send,
            Some(REQUEST_EDITOR_CONTEXT),
        )]);
    });
    let request = GrpcRequest {
        id: ItemId::new(),
        name: String::from("Greeter"),
        target: server.address().to_string(),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: DescriptorSource::default(),
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| GrpcEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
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
                .position(|each| each.service == "helloworld.Greeter" && each.method == "SayHello")
                .expect("SayHello is listed");
            editor.choose_method(index, window, cx);
        });
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text("{ \"name\": \"Ada\" }", cx));
    });
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

/// The gRPC calls the Console recorded — one per call that went out.
fn grpc_calls(cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| {
        cx.global::<console::ConsoleStore>()
            .entries()
            .iter()
            .filter(|entry| entry.protocol == "grpc")
            .count()
    })
}

/// Wait for the call to finish, then let any stray second call show itself. The reply
/// may already be in when the click or keystroke returns (tokio answers in real time),
/// so the call is proven by its response rather than by catching it in flight.
async fn finish_call(editor: &Entity<GrpcEditor>, cx: &mut VisualTestContext) {
    wait_until(editor, cx, |editor, _| {
        editor.last_response().is_some() && !editor.is_invoking()
    })
    .await;
    let executor = cx.executor();
    for _ in 0..5 {
        executor.run_until_parked();
        executor.timer(Duration::from_millis(50)).await;
    }
    executor.run_until_parked();
}

fn status(editor: &Entity<GrpcEditor>, cx: &mut VisualTestContext) -> Option<&'static str> {
    cx.read(|cx| {
        editor
            .read(cx)
            .last_response()
            .map(|response| response.status.code_name)
    })
}

#[gpui::test]
async fn test_clicking_invoke_makes_exactly_one_call(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = ready_to_invoke(&runtime, &server, cx).await;
    let before = grpc_calls(cx);
    assert_eq!(status(&editor, cx), None, "nothing was invoked yet");

    let invoke = cx
        .debug_bounds(GRPC_INVOKE_SELECTOR)
        .expect("the Invoke button is drawn");
    cx.simulate_click(invoke.center(), Modifiers::none());
    finish_call(&editor, cx).await;

    assert_eq!(status(&editor, cx), Some("OK"));
    assert_eq!(grpc_calls(cx) - before, 1, "one click, one call");
}

#[gpui::test]
async fn test_the_send_keystroke_invokes_the_method_exactly_once(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = ready_to_invoke(&runtime, &server, cx).await;
    let before = grpc_calls(cx);
    assert_eq!(status(&editor, cx), None, "nothing was invoked yet");

    cx.update(|window, cx| {
        let focus = editor.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    cx.simulate_keystrokes("ctrl-enter");
    finish_call(&editor, cx).await;

    assert_eq!(status(&editor, cx), Some("OK"));
    assert_eq!(grpc_calls(cx) - before, 1, "one keystroke, one call");
}
