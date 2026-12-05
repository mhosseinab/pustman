//! A reflection load against a server that accepts and never answers ends in the
//! answer-timeout error with Retry, and Cancel stops a load that is still waiting.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{App, Entity, Modifiers, TestAppContext, VisualTestContext};
use grpc_client::grpc_channel::Timeouts;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use ui::test_support::{draw_window, init_test};

use super::grpc_descriptors::LOAD_CANCELLED;
use super::{
    Descriptors, GRPC_DESCRIPTOR_CANCEL_SELECTOR, GRPC_DESCRIPTOR_ERROR_SELECTOR, GrpcEditor,
};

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
        name: String::from("Silent"),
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

/// Accepts every connection and never writes a byte.
fn silent_server(runtime: &tokio::runtime::Runtime) -> (SocketAddr, JoinHandle<()>) {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("a local port");
    let address = listener.local_addr().expect("the bound address");
    let task = runtime.spawn(async move {
        let mut held: Vec<TcpStream> = Vec::new();
        while let Ok((stream, _peer)) = listener.accept().await {
            held.push(stream);
        }
    });
    (address, task)
}

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    request: GrpcRequest,
    timeouts: Timeouts,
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
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_reflection_timeouts(timeouts);
            editor.load_descriptors(cx);
        })
    });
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
        executor.timer(Duration::from_millis(50)).await;
    }
    panic!("the condition did not hold within 10 seconds");
}

#[gpui::test]
async fn test_a_silent_server_ends_the_loading_state_in_the_answer_timeout_with_retry(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let (address, server) = silent_server(&runtime);
    let timeouts = Timeouts {
        connect: Duration::from_secs(5),
        answer: Duration::from_millis(200),
        reflection: Duration::from_secs(5),
    };
    let (editor, cx) = open_editor(&runtime, request(address.to_string()), timeouts, cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).descriptors().clone()),
        Descriptors::Loading
    );

    wait_until(&editor, cx, |editor, _| {
        !matches!(editor.descriptors(), Descriptors::Loading)
    })
    .await;

    assert_eq!(
        cx.read(|cx| editor.read(cx).descriptors().clone()),
        Descriptors::Failed(format!(
            "{address} accepted the connection but didn't answer the reflection request within 200 ms."
        ))
    );
    draw_window(cx);
    assert!(
        cx.debug_bounds(GRPC_DESCRIPTOR_ERROR_SELECTOR).is_some(),
        "the error row, with Retry, is drawn"
    );
    assert!(
        cx.debug_bounds(GRPC_DESCRIPTOR_CANCEL_SELECTOR).is_none(),
        "Cancel goes away with the loading state"
    );
    server.abort();
}

#[gpui::test]
async fn test_cancel_stops_a_reflection_load_that_is_still_waiting(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (address, server) = silent_server(&runtime);
    let timeouts = Timeouts {
        connect: Duration::from_secs(5),
        answer: Duration::from_millis(600),
        reflection: Duration::from_secs(5),
    };
    let (editor, cx) = open_editor(&runtime, request(address.to_string()), timeouts, cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).descriptors().clone()),
        Descriptors::Loading
    );

    let cancel = cx
        .debug_bounds(GRPC_DESCRIPTOR_CANCEL_SELECTOR)
        .expect("Cancel is drawn while loading");
    cx.simulate_click(cancel.center(), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(
        cx.read(|cx| editor.read(cx).descriptors().clone()),
        Descriptors::Failed(String::from(LOAD_CANCELLED))
    );

    // Past the answer timeout the stopped load has not come back with its error.
    let executor = cx.executor();
    for _ in 0..20 {
        executor.timer(Duration::from_millis(50)).await;
        executor.run_until_parked();
    }
    assert_eq!(
        cx.read(|cx| editor.read(cx).descriptors().clone()),
        Descriptors::Failed(String::from(LOAD_CANCELLED))
    );
    server.abort();
}
