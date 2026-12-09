//! Only a newer MAJOR `format_version` makes a workspace read-only (REQ-WSP-04): a
//! same-major version, or one that does not parse as a version, shows no banner and lets
//! a save press through to the save handlers.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use api_model::ItemId;
use gpui::{Entity, TestAppContext, VisualTestContext};
use pustman_actions::workspace::{OpenWorkspace, Save};
use ui::components::banner::banner_message_selector;
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test};

use super::{READ_ONLY_MESSAGE, SAVE_REFUSED_MESSAGE, is_read_only};
use crate::{Workspace, init};

fn workspace_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    (workspace, cx)
}

fn workspace_with_version(root: &Path, format_version: &str) {
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Pets workspace",
        "format_version": format_version,
    });
    let bytes = serde_json::to_string_pretty(&document).expect("the fixture serializes");
    std::fs::write(root.join("pustman.json"), bytes).expect("the fixture file is written");
}

fn assert_writable(format_version: &str, cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path();
    workspace_with_version(root, format_version);
    let (_workspace, cx) = workspace_window(cx);
    let saves = Rc::new(Cell::new(0));
    cx.update(|_, cx| {
        let saves = saves.clone();
        cx.on_action(move |_: &Save, _cx| saves.set(saves.get() + 1));
    });

    cx.dispatch_action(OpenWorkspace);
    cx.run_until_parked();
    cx.simulate_path_prompt_response(|_| Some(vec![root.to_path_buf()]));
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        !cx.read(is_read_only),
        "format_version {format_version} is not read-only"
    );
    assert!(
        cx.debug_bounds(banner_message_selector(READ_ONLY_MESSAGE).leak())
            .is_none(),
        "format_version {format_version} shows no read-only banner"
    );

    cx.dispatch_action(Save);
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(saves.get(), 1, "Save reached the save handlers");
    assert!(
        cx.debug_bounds(toast_message_selector(SAVE_REFUSED_MESSAGE).leak())
            .is_none(),
        "no read-only refusal for format_version {format_version}"
    );
}

#[gpui::test]
fn a_same_major_newer_minor_workspace_is_writable(cx: &mut TestAppContext) {
    assert_writable("1.9", cx);
}

#[gpui::test]
fn a_garbled_format_version_is_not_treated_as_read_only(cx: &mut TestAppContext) {
    assert_writable("not-a-version", cx);
}
