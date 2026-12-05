//! The Console's Export HAR entry point: `console::ExportHar` on the panel
//! opens the dialog over the workspace.

use gpui::{AppContext as _, TestAppContext};
use pustman_actions::console::ExportHar;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::ConsolePanel;
use crate::har_export_dialog::HarExportDialog;

#[gpui::test]
fn test_export_har_action_opens_the_dialog(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| cx.new(|cx| ConsolePanel::new(window, cx)));

    panel.update_in(cx, |panel, window, cx| {
        panel.export_har(&ExportHar, window, cx)
    });
    draw_window(cx);

    let open = cx.read(|cx| {
        workspace
            .read(cx)
            .modal_layer()
            .active_modal::<HarExportDialog>()
            .is_some()
    });
    assert!(open, "ExportHar opens the Export HAR dialog");
}
