//! "Import .proto files": the chosen files land under `protos/` with their
//! relative paths, the request loads from there, and a collision asks first.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use api_model::{Auth, DescriptorSource, GrpcRequest, ItemId};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::super::{Descriptors, GrpcEditor};
use super::ProtoImportConfirm;

const GREETER: &str = r#"syntax = "proto3";
package demo;
import "common/types.proto";
service Greeter { rpc SayHello (common.Name) returns (common.Name); }
"#;

const TYPES: &str = r#"syntax = "proto3";
package common;
message Name { string value = 1; }
"#;

fn request() -> GrpcRequest {
    GrpcRequest {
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
        descriptor_source: DescriptorSource::default(),
        extra: BTreeMap::new(),
    }
}

/// A workspace window with one gRPC tab whose workspace folder is `root`.
fn open_editor<'a>(
    root: &Path,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<GrpcEditor>,
    &'a mut VisualTestContext,
) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let root = root.to_path_buf();
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| {
            let mut editor = GrpcEditor::new(request(), window, cx);
            editor.workspace_root = Some(root);
            editor
        });
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_item(editor.clone(), cx));
        });
        editor
    });
    draw_window(cx);
    (workspace, editor, cx)
}

/// Source files `greeter.proto` and `common/types.proto` under a fresh folder.
fn sources() -> (tempfile::TempDir, Vec<PathBuf>) {
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::create_dir_all(dir.path().join("src/common")).expect("mkdir");
    let greeter = dir.path().join("src/greeter.proto");
    let types = dir.path().join("src/common/types.proto");
    std::fs::write(&greeter, GREETER).expect("write");
    std::fs::write(&types, TYPES).expect("write");
    (dir, vec![greeter, types])
}

fn import(editor: &Entity<GrpcEditor>, chosen: Vec<PathBuf>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.import_chosen(chosen, window, cx))
    });
    cx.run_until_parked();
    draw_window(cx);
}

fn confirm(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<ProtoImportConfirm>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .modal_layer()
            .active_modal::<ProtoImportConfirm>()
    })
}

#[gpui::test]
fn import_copies_into_protos_and_sets_import_paths(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temp dir");
    let (_sources, chosen) = sources();
    let (_workspace, editor, cx) = open_editor(root.path(), cx);

    import(&editor, chosen, cx);

    assert_eq!(
        std::fs::read_to_string(root.path().join("protos/greeter.proto")).expect("copied"),
        GREETER
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("protos/common/types.proto")).expect("copied"),
        TYPES
    );
    let source = cx.read(|cx| editor.read(cx).draft().descriptor_source.clone());
    let DescriptorSource::ProtoFiles {
        files,
        import_paths,
        ..
    } = source
    else {
        panic!("the source is .proto files: {source:?}");
    };
    assert_eq!(
        files,
        vec![
            String::from("protos/greeter.proto"),
            String::from("protos/common/types.proto")
        ]
    );
    assert_eq!(import_paths, vec![String::from("protos")]);
}

#[gpui::test]
fn collision_asks_before_overwrite(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temp dir");
    std::fs::create_dir_all(root.path().join("protos")).expect("mkdir");
    let existing = root.path().join("protos/greeter.proto");
    std::fs::write(&existing, "// the team's version\n").expect("write");
    let (_sources, chosen) = sources();
    let (workspace, editor, cx) = open_editor(root.path(), cx);

    import(&editor, chosen.clone(), cx);
    let modal = confirm(&workspace, cx).expect("the overwrite confirm opens");
    assert_eq!(
        cx.read(|cx| modal.read(cx).collisions().to_vec()),
        vec![String::from("protos/greeter.proto")]
    );
    assert!(
        cx.debug_bounds(super::PROTO_IMPORT_CONFIRM_SELECTOR)
            .is_some()
    );
    assert_eq!(
        std::fs::read_to_string(&existing).expect("read"),
        "// the team's version\n",
        "nothing is overwritten before the answer"
    );
    assert!(!root.path().join("protos/common/types.proto").exists());

    cx.update(|_window, cx| modal.update(cx, |modal, cx| modal.cancel(cx)));
    cx.run_until_parked();
    assert!(confirm(&workspace, cx).is_none());
    assert_eq!(
        std::fs::read_to_string(&existing).expect("read"),
        "// the team's version\n",
        "Cancel copies nothing"
    );

    import(&editor, chosen, cx);
    let modal = confirm(&workspace, cx).expect("the confirm opens again");
    cx.update(|window, cx| modal.update(cx, |modal, cx| modal.overwrite(window, cx)));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&existing).expect("read"), GREETER);
}

#[gpui::test]
fn imported_protos_reload_method_list(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temp dir");
    let (_sources, chosen) = sources();
    let (_workspace, editor, cx) = open_editor(root.path(), cx);

    import(&editor, chosen, cx);

    let (descriptors, methods) = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.descriptors().clone(),
            editor
                .methods()
                .iter()
                .map(|method| format!("{}/{}", method.service, method.method))
                .collect::<Vec<_>>(),
        )
    });
    assert_eq!(descriptors, Descriptors::Loaded);
    assert_eq!(methods, vec![String::from("demo.Greeter/SayHello")]);
}

#[gpui::test]
fn a_file_that_is_not_a_proto_is_refused_with_a_toast(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temp dir");
    let (sources, mut chosen) = sources();
    let notes = sources.path().join("src/notes.txt");
    std::fs::write(&notes, "hi").expect("write");
    chosen.push(notes);
    let (workspace, editor, cx) = open_editor(root.path(), cx);

    import(&editor, chosen, cx);

    assert!(!root.path().join("protos").exists());
    let shown = cx.read(|cx| workspace.read(cx).toasts().read(cx).len());
    assert_eq!(shown, 1, "the refusal is a toast");
}

#[test]
fn plan_keeps_paths_relative_to_the_shared_folder() {
    let plan = super::plan_import(&[
        PathBuf::from("/a/src/greeter.proto"),
        PathBuf::from("/a/src/common/types.proto"),
    ])
    .expect("a plan");
    let destinations: Vec<&str> = plan.iter().map(|copy| copy.destination.as_str()).collect();
    assert_eq!(
        destinations,
        vec!["protos/greeter.proto", "protos/common/types.proto"]
    );
}

#[gpui::test]
fn enter_on_the_collision_confirm_cancels_instead_of_overwriting(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temp dir");
    std::fs::create_dir_all(root.path().join("protos")).expect("mkdir");
    let existing = root.path().join("protos/greeter.proto");
    std::fs::write(&existing, "// the team's version\n").expect("write");
    let (_sources, chosen) = sources();
    let (workspace, editor, cx) = open_editor(root.path(), cx);

    import(&editor, chosen, cx);
    assert!(confirm(&workspace, cx).is_some());
    draw_window(cx);
    ui::test_support::press_key(cx, "enter");
    cx.run_until_parked();

    assert!(confirm(&workspace, cx).is_none(), "Enter answers Cancel");
    assert_eq!(
        std::fs::read_to_string(&existing).expect("read"),
        "// the team's version\n"
    );
    assert!(!root.path().join("protos/common/types.proto").exists());
}

#[gpui::test]
fn names_differing_only_in_case_are_refused_with_a_toast(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temp dir");
    let (sources, mut chosen) = sources();
    std::fs::create_dir_all(sources.path().join("src/a")).expect("mkdir");
    for name in ["src/a/Foo.proto", "src/a/foo.proto"] {
        let path = sources.path().join(name);
        std::fs::write(&path, TYPES).expect("write");
        chosen.push(path);
    }
    let (workspace, editor, cx) = open_editor(root.path(), cx);

    import(&editor, chosen, cx);

    assert!(!root.path().join("protos").exists());
    let shown = cx.read(|cx| workspace.read(cx).toasts().read(cx).len());
    assert_eq!(shown, 1, "the refusal is a toast");
}

#[test]
fn the_case_refusal_names_both_files() {
    let error = super::plan_import(&[PathBuf::from("/a/Foo.proto"), PathBuf::from("/a/foo.proto")])
        .expect_err("refused");
    assert!(
        error.contains("/a/Foo.proto") && error.contains("/a/foo.proto"),
        "{error}"
    );
}

#[gpui::test]
fn a_collision_that_changes_after_the_confirm_aborts_the_copy(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temp dir");
    std::fs::create_dir_all(root.path().join("protos/common")).expect("mkdir");
    let existing = root.path().join("protos/greeter.proto");
    std::fs::write(&existing, "// the team's version\n").expect("write");
    let (_sources, chosen) = sources();
    let (workspace, editor, cx) = open_editor(root.path(), cx);

    import(&editor, chosen, cx);
    let modal = confirm(&workspace, cx).expect("the overwrite confirm opens");
    let other = root.path().join("protos/common/types.proto");
    std::fs::write(&other, "// appeared meanwhile\n").expect("write");
    cx.update(|window, cx| modal.update(cx, |modal, cx| modal.overwrite(window, cx)));
    cx.run_until_parked();

    assert_eq!(
        std::fs::read_to_string(&existing).expect("read"),
        "// the team's version\n"
    );
    assert_eq!(
        std::fs::read_to_string(&other).expect("read"),
        "// appeared meanwhile\n"
    );
    let shown = cx.read(|cx| workspace.read(cx).toasts().read(cx).len());
    assert_eq!(shown, 1, "the abort is a toast");
}

#[cfg(unix)]
#[gpui::test]
fn a_symlinked_protos_folder_is_refused_with_a_toast(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temp dir");
    let outside = tempfile::tempdir().expect("a temp dir");
    std::os::unix::fs::symlink(outside.path(), root.path().join("protos")).expect("link");
    let (_sources, chosen) = sources();
    let (workspace, editor, cx) = open_editor(root.path(), cx);

    import(&editor, chosen, cx);

    assert!(!outside.path().join("greeter.proto").exists());
    let shown = cx.read(|cx| workspace.read(cx).toasts().read(cx).len());
    assert_eq!(shown, 1, "the refusal is a toast");
}
