//! The Definition panel's keyboard actions, lazy expansion and reload refresh, against
//! `.proto` files in a temp dir.

use std::collections::BTreeMap;
use std::path::Path;

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::grpc_definition::DefinitionRowKind;
use super::{Descriptors, GrpcEditor};

const PROTO: &str = r#"
syntax = "proto3";
package shop;

service Shop { rpc Call (Outer) returns (Outer); }

enum Kind { SMALL = 0; LARGE = 1; }
message Inner { string x = 1; }
message Outer { Inner inner = 1; Kind kind = 2; }
"#;

fn request(file: &Path) -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: String::from("Shop"),
        target: String::from("localhost:1"),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: DescriptorSource::ProtoFiles {
            files: vec![file.to_string_lossy().into_owned()],
            import_paths: Vec::new(),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    }
}

async fn wait_loaded(editor: &Entity<GrpcEditor>, cx: &mut VisualTestContext) {
    let executor = cx.executor();
    for _ in 0..200 {
        executor.run_until_parked();
        let loaded = cx.read(|cx| matches!(editor.read(cx).descriptors(), Descriptors::Loaded));
        if loaded {
            return;
        }
        executor.timer(std::time::Duration::from_millis(50)).await;
    }
    panic!("the descriptors did not load within 10 seconds");
}

async fn open_panel<'a>(
    file: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<GrpcEditor>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let request = request(file);
    let (editor, cx) = cx.add_window_view(|window, cx| GrpcEditor::new(request, window, cx));
    draw_window(cx);
    wait_loaded(&editor, cx).await;
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.choose_method(0, window, cx);
            editor.toggle_definition(cx);
        })
    });
    draw_window(cx);
    (editor, cx)
}

fn rows(editor: &Entity<GrpcEditor>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        editor
            .read(cx)
            .definition_rows()
            .iter()
            .map(|row| match &row.kind {
                DefinitionRowKind::Field { .. } => row.path.clone(),
                DefinitionRowKind::EnumValues(line) => line.clone(),
            })
            .collect()
    })
}

#[gpui::test]
async fn arrow_keys_expand_and_collapse_rows_and_show_enum_values(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("temp dir");
    let file = directory.path().join("shop.proto");
    std::fs::write(&file, PROTO).expect("write proto");
    let (editor, cx) = open_panel(&file, cx).await;
    assert_eq!(rows(&editor, cx), vec!["inner", "kind"]);

    cx.update(|window, cx| {
        let focus = editor.read(cx).definition_focus_handle();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("right");
    assert_eq!(rows(&editor, cx), vec!["inner", "inner.x", "kind"]);
    cx.simulate_keystrokes("left");
    assert_eq!(rows(&editor, cx), vec!["inner", "kind"]);

    cx.simulate_keystrokes("down enter");
    assert_eq!(
        rows(&editor, cx),
        vec!["inner", "kind", "enum Kind  SMALL = 0 · LARGE = 1"]
    );
}

#[gpui::test]
async fn reloading_descriptors_updates_the_open_panel(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("temp dir");
    let file = directory.path().join("shop.proto");
    std::fs::write(&file, PROTO).expect("write proto");
    let (editor, cx) = open_panel(&file, cx).await;
    assert_eq!(rows(&editor, cx), vec!["inner", "kind"]);

    let changed = PROTO.replace("Kind kind = 2;", "Kind kind = 2; int32 extra = 3;");
    std::fs::write(&file, changed).expect("rewrite proto");
    editor.update(cx, |editor, cx| editor.load_descriptors(cx));
    wait_loaded(&editor, cx).await;
    assert_eq!(rows(&editor, cx), vec!["inner", "kind", "extra"]);
}
