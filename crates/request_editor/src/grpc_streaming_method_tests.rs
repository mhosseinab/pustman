//! An ended stream's status names its method once the tab moved to another one.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{Entity, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use ui::test_support::{draw_window, init_test};

use super::StreamPhase;
use crate::grpc_editor::{Descriptors, GrpcEditor};

fn choose(editor: &Entity<GrpcEditor>, method: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let index = editor
                .methods()
                .iter()
                .position(|each| each.service == "streaming.Echo" && each.method == method)
                .expect("the method is listed");
            editor.choose_method(index, window, cx);
        })
    });
}

async fn wait_for(
    editor: &Entity<GrpcEditor>,
    cx: &mut VisualTestContext,
    done: impl Fn(&GrpcEditor) -> bool,
) {
    let executor = cx.executor();
    for _ in 0..200 {
        executor.run_until_parked();
        if cx.read(|cx| done(editor.read(cx))) {
            return;
        }
        executor.timer(Duration::from_millis(50)).await;
    }
    panic!("the condition did not hold within 10 seconds");
}

#[gpui::test]
async fn test_an_ended_status_names_its_method_after_the_method_changes(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime");
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let request = GrpcRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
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
    let (editor, cx) = cx.add_window_view(move |window, cx| GrpcEditor::new(request, window, cx));
    draw_window(cx);
    wait_for(&editor, cx, |editor| {
        !matches!(editor.descriptors(), Descriptors::Loading)
    })
    .await;
    choose(&editor, "ServerStream", cx);
    cx.update(|_window, cx| {
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text(r#"{ "payload": "hi" }"#, cx));
    });
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.invoke(cx)));
    wait_for(&editor, cx, |editor| {
        matches!(editor.stream_phase(), StreamPhase::Ended(_))
    })
    .await;
    assert_eq!(
        cx.read(|cx| editor.read(cx).stream_status_text()),
        "Status: OK (0)"
    );

    choose(&editor, "Bidi", cx);
    draw_window(cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).stream_status_text()),
        "streaming.Echo/ServerStream · Status: OK (0)"
    );
}
