//! The method picker's highlight jumps with Ctrl+Home/Ctrl+End and moves a page with
//! PageUp/PageDown.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::PickerRow;
use crate::grpc_editor::{Descriptors, GrpcEditor};

/// The highlighted method as `service/method`.
fn highlighted(editor: &Entity<GrpcEditor>, cx: &mut VisualTestContext) -> String {
    cx.read(|cx| {
        let editor = editor.read(cx);
        let picker = editor.picker.as_ref().expect("the picker is open");
        let row = picker.selected.and_then(|row| picker.rows.get(row));
        let Some(PickerRow::Method(index)) = row else {
            panic!("a method row is highlighted");
        };
        let method = &editor.methods()[*index];
        format!("{}/{}", method.service, method.method)
    })
}

#[gpui::test]
async fn test_ctrl_home_and_ctrl_end_jump_to_the_first_and_last_method(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../grpc_client/tests/fixtures");
    let protos = fixtures.join("protos");
    let files = ["helloworld.proto", "streaming.proto"]
        .map(|file| protos.join(file).to_string_lossy().into_owned())
        .to_vec();
    let request = GrpcRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        target: String::from("localhost:50051"),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: DescriptorSource::ProtoFiles {
            files,
            import_paths: ["protos", "include"]
                .map(|path| fixtures.join(path).to_string_lossy().into_owned())
                .to_vec(),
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
    let names: Vec<String> = cx.read(|cx| {
        editor
            .read(cx)
            .methods()
            .iter()
            .map(|method| format!("{}/{}", method.service, method.method))
            .collect()
    });
    assert!(names.len() > 2, "{names:?}");
    let (first, last) = (names[0].clone(), names[names.len() - 1].clone());

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.open_picker(window, cx)));
    draw_window(cx);
    assert_eq!(highlighted(&editor, cx), first);

    cx.simulate_keystrokes("ctrl-end");
    assert_eq!(highlighted(&editor, cx), last);
    cx.simulate_keystrokes("ctrl-home");
    assert_eq!(highlighted(&editor, cx), first);
    cx.simulate_keystrokes("pagedown");
    assert_eq!(highlighted(&editor, cx), last, "fewer methods than a page");
    cx.simulate_keystrokes("pageup");
    assert_eq!(highlighted(&editor, cx), first);
}
