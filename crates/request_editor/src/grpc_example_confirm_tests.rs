//! "Use example message" asks before it replaces a hand-edited message.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::{Descriptors, GrpcEditor};

const EDITED: &str = r#"{ "name": "mine" }"#;

async fn editor_with_hello(
    cx: &mut TestAppContext,
) -> (Entity<GrpcEditor>, &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let proto = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../grpc_client/tests/fixtures/protos/helloworld.proto");
    let request = GrpcRequest {
        id: ItemId::new(),
        name: String::from("Greeter"),
        target: String::from("localhost:50051"),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: DescriptorSource::ProtoFiles {
            files: vec![proto.to_string_lossy().into_owned()],
            import_paths: Vec::new(),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| GrpcEditor::new(request, window, cx));
    draw_window(cx);
    let executor = cx.executor();
    for _ in 0..200 {
        executor.run_until_parked();
        if cx.read(|cx| *editor.read(cx).descriptors() == Descriptors::Loaded) {
            break;
        }
        executor.timer(Duration::from_millis(50)).await;
    }
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let index = editor
                .methods()
                .iter()
                .position(|method| method.method == "SayHello")
                .expect("SayHello is listed");
            editor.choose_method(index, window, cx);
        })
    });
    cx.update(|_window, cx| {
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text(EDITED, cx));
    });
    cx.run_until_parked();
    (editor, cx)
}

fn message(editor: &Entity<GrpcEditor>, cx: &mut VisualTestContext) -> String {
    cx.read(|cx| editor.read(cx).message_input().read(cx).text())
}

#[gpui::test]
async fn test_cancelling_the_example_confirm_keeps_the_edited_message(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with_hello(cx).await;

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.request_example(window, cx)));
    draw_window(cx);
    assert!(cx.read(|cx| editor.read(cx).is_example_confirm_open()));
    assert_eq!(message(&editor, cx), EDITED, "nothing is replaced yet");

    cx.simulate_keystrokes("escape");
    draw_window(cx);
    assert!(!cx.read(|cx| editor.read(cx).is_example_confirm_open()));
    assert_eq!(message(&editor, cx), EDITED);
}

#[gpui::test]
async fn test_confirming_the_example_replaces_the_edited_message(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with_hello(cx).await;

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.request_example(window, cx);
            editor.answer_example_confirm(true, window, cx);
        })
    });
    draw_window(cx);
    let replaced = message(&editor, cx);
    assert_ne!(replaced, EDITED);
    let example: serde_json::Value = serde_json::from_str(&replaced).expect("the example is JSON");
    assert!(example.get("name").is_some(), "{replaced}");
}
