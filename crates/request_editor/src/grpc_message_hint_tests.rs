//! The empty message editor shows a hint of its own, not a numbered placeholder line.

use std::collections::BTreeMap;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};

use super::{GRPC_MESSAGE_HINT_SELECTOR, GrpcEditor};

#[gpui::test]
fn test_the_hint_shows_only_while_the_message_is_empty(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let request = GrpcRequest {
        id: ItemId::new(),
        name: String::from("Greeter"),
        target: String::new(),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: true,
        descriptor_source: DescriptorSource::ProtoFiles {
            files: Vec::new(),
            import_paths: Vec::new(),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| GrpcEditor::new(request, window, cx));
    draw_window(cx);
    assert!(cx.debug_bounds(GRPC_MESSAGE_HINT_SELECTOR).is_some());
    assert!(
        cx.read(|cx| editor.read(cx).message_input().read(cx).placeholder().len()) > 0,
        "the placeholder still names the editor"
    );

    cx.update(|_window, cx| {
        let input = editor.read(cx).message_input().clone();
        input.update(cx, |area, cx| area.set_text("{}", cx));
    });
    cx.run_until_parked();
    draw_window(cx);
    assert!(cx.debug_bounds(GRPC_MESSAGE_HINT_SELECTOR).is_none());
}
