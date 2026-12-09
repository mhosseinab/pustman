//! A gRPC request without TLS shows the "Plaintext" flag beside Invoke.

use std::collections::BTreeMap;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};

use super::{GRPC_PLAINTEXT_FLAG_SELECTOR, GrpcEditor, is_plaintext};

fn request(target: &str, tls: bool) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: String::from("Greeter"),
        target: target.to_string(),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls,
        descriptor_source: DescriptorSource::ProtoFiles {
            files: Vec::new(),
            import_paths: Vec::new(),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    }
}

#[test]
fn test_the_target_scheme_decides_over_the_tls_switch() {
    assert!(is_plaintext(&request("localhost:50051", false)));
    assert!(!is_plaintext(&request("localhost:50051", true)));
    assert!(is_plaintext(&request("http://api.example.com", true)));
    assert!(!is_plaintext(&request("grpcs://api.example.com", false)));
}

#[gpui::test]
fn test_turning_tls_off_shows_the_plaintext_flag(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| {
        GrpcEditor::new(request("api.example.com:443", true), window, cx)
    });
    draw_window(cx);
    assert!(cx.debug_bounds(GRPC_PLAINTEXT_FLAG_SELECTOR).is_none());

    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.set_tls(false, cx)));
    draw_window(cx);
    assert!(
        cx.debug_bounds(GRPC_PLAINTEXT_FLAG_SELECTOR).is_some(),
        "the flag is drawn while the call goes without TLS"
    );
}
