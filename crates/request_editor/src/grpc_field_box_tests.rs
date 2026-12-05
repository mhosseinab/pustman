//! The gRPC editor's bordered single-line fields are one box each (fix-input-box): the
//! schema row's proto-path field and the Settings tab's deadline field show only their
//! own border as the focus indicator, with the text at the box's inset.

use std::collections::BTreeMap;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{Entity, TestAppContext, VisualTestContext};
use text_input::field_box_test_support::assert_single_boxed_field;
use ui::test_support::{draw_window, init_test};

use super::{
    GRPC_DEADLINE_FIELD_SELECTOR, GRPC_SOURCE_PATH_FIELD_SELECTOR, GrpcEditor, SETTINGS_TAB_INDEX,
};

/// An editor on `.proto` files (so the path field shows) with no deadline and no
/// target to dial.
fn open_editor(cx: &mut TestAppContext) -> (Entity<GrpcEditor>, &mut VisualTestContext) {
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
        tls: false,
        descriptor_source: DescriptorSource::ProtoFiles {
            files: Vec::new(),
            import_paths: Vec::new(),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| GrpcEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

#[gpui::test]
fn test_focused_grpc_proto_path_field_shows_one_box_with_text_at_its_inset(
    cx: &mut TestAppContext,
) {
    let (editor, cx) = open_editor(cx);
    let input = cx.read(|cx| editor.read(cx).source_path_input.clone());
    assert_single_boxed_field(cx, &input, GRPC_SOURCE_PATH_FIELD_SELECTOR);
}

#[gpui::test]
fn test_focused_grpc_deadline_field_shows_one_box_with_text_at_its_inset(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx);
    editor.update(cx, |editor, cx| {
        editor.active_tab = SETTINGS_TAB_INDEX;
        cx.notify();
    });
    draw_window(cx);
    let input = cx.read(|cx| editor.read(cx).deadline_input.clone());
    assert_single_boxed_field(cx, &input, GRPC_DEADLINE_FIELD_SELECTOR);
}
