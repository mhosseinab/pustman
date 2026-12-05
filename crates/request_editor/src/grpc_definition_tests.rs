//! The Definition panel and the picker's signatures against `grpc_client`'s in-process
//! test server (reflection).

use std::collections::BTreeMap;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{Entity, TestAppContext, VisualTestContext};
use grpc_client::test_server::{Reflection, TestServer};
use ui::test_support::{draw_window, init_test};

use super::super::grpc_method_picker::{signature, signature_parts};
use super::super::{Descriptors, GrpcEditor};
use super::{DefinitionRowKind, DefinitionSide};

/// `(service/method, signature, signature spans)`.
type Signature = (String, String, Vec<(String, bool)>);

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
        name: String::from("Greeter"),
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

async fn loaded<'a>(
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
    });
    let target = server.address().to_string();
    let (editor, cx) =
        cx.add_window_view(|window, cx| GrpcEditor::new(request(target), window, cx));
    draw_window(cx);
    let executor = cx.executor();
    for _ in 0..200 {
        executor.run_until_parked();
        let loading = cx.read(|cx| matches!(editor.read(cx).descriptors(), Descriptors::Loading));
        if !loading {
            return (editor, cx);
        }
        executor.timer(std::time::Duration::from_millis(50)).await;
    }
    panic!("the descriptors did not load within 10 seconds");
}

fn choose(editor: &Entity<GrpcEditor>, service: &str, method: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let index = editor
                .methods()
                .iter()
                .position(|each| each.service == service && each.method == method)
                .expect("the method is listed");
            editor.choose_method(index, window, cx);
        })
    });
}

fn field_rows(editor: &Entity<GrpcEditor>, cx: &VisualTestContext) -> Vec<(String, String, u32)> {
    cx.read(|cx| {
        editor
            .read(cx)
            .definition_rows()
            .iter()
            .filter_map(|row| match &row.kind {
                DefinitionRowKind::Field {
                    name,
                    type_name,
                    number,
                    ..
                } => Some((name.clone(), type_name.clone(), *number)),
                DefinitionRowKind::EnumValues(_) => None,
            })
            .collect()
    })
}

#[gpui::test]
async fn definition_panel_switches_input_output(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = loaded(&runtime, &server, cx).await;
    choose(&editor, "helloworld.Greeter", "SayHello", cx);
    assert!(!cx.read(|cx| editor.read(cx).is_definition_open()));

    editor.update(cx, |editor, cx| editor.toggle_definition(cx));
    draw_window(cx);
    assert!(cx.read(|cx| editor.read(cx).is_definition_open()));
    assert_eq!(
        cx.read(|cx| editor.read(cx).definition_message().map(str::to_string)),
        Some(String::from("helloworld.HelloRequest"))
    );
    assert_eq!(
        field_rows(&editor, cx),
        vec![(String::from("name"), String::from("string"), 1)]
    );

    editor.update(cx, |editor, cx| {
        editor.set_definition_side(DefinitionSide::Output, cx)
    });
    draw_window(cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).definition_side()),
        DefinitionSide::Output
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).definition_message().map(str::to_string)),
        Some(String::from("helloworld.HelloReply"))
    );
    assert_eq!(
        field_rows(&editor, cx),
        vec![(String::from("message"), String::from("string"), 1)]
    );

    choose(&editor, "streaming.Echo", "Bidi", cx);
    draw_window(cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).definition_message().map(str::to_string)),
        Some(String::from("common.Pong")),
        "picking another method shows its message on the same side"
    );
}

#[gpui::test]
async fn picker_rows_show_input_and_output_types(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = runtime
        .block_on(TestServer::start(Reflection::V1))
        .expect("the test server starts");
    let (editor, cx) = loaded(&runtime, &server, cx).await;

    let signatures: Vec<Signature> = cx.read(|cx| {
        editor
            .read(cx)
            .methods()
            .iter()
            .map(|method| {
                (
                    format!("{}/{}", method.service, method.method),
                    signature(method),
                    signature_parts(method),
                )
            })
            .collect()
    });
    let find = |name: &str| {
        signatures
            .iter()
            .find(|(method, _, _)| method == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} is listed"))
    };
    let (_, unary, unary_parts) = find("helloworld.Greeter/SayHello");
    assert_eq!(unary, "HelloRequest → HelloReply");
    let types: Vec<&str> = unary_parts
        .iter()
        .filter(|(_, is_type)| *is_type)
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(
        types,
        vec!["HelloRequest", "HelloReply"],
        "type names are the link spans"
    );
    let (_, bidi, _) = find("streaming.Echo/Bidi");
    assert_eq!(bidi, "stream Ping → stream Pong");

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.open_picker(window, cx)));
    draw_window(cx);
    assert!(cx.read(|cx| editor.read(cx).is_picker_open()));
}
