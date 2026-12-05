//! The Export HAR dialog's "Include secret values" box: the Console stores
//! masked values only, so the box is drawn disabled with the reason, and clicking it
//! changes nothing.

use api_model::SecretValues;
use gpui::{Modifiers, TestAppContext};
use ui::components::banner::banner_message_selector;
use ui::components::toggle::toggle_label_selector;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use crate::har_export_dialog::{EXPORT_LABEL, HarExportDialog, INCLUDE_SECRETS_LABEL};

const MASKED_BANNER: &str = "Secret values and Authorization headers are masked in the file.";

#[gpui::test]
fn include_secret_values_is_drawn_disabled_with_the_reason(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let weak = workspace.downgrade();
    let path = std::env::temp_dir().join("pustman-never-written.har");
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, |_, cx| {
                HarExportDialog::new(None, Vec::new(), SecretValues::new(), path, weak, cx)
            });
        });
    });
    draw_window(cx);
    let label_selector: &'static str = toggle_label_selector(INCLUDE_SECRETS_LABEL).leak();
    let label = cx
        .debug_bounds(label_selector)
        .expect("the label names why the box is unavailable");

    cx.simulate_click(label.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    let dialog = cx
        .read(|cx| {
            workspace
                .read(cx)
                .modal_layer()
                .active_modal::<HarExportDialog>()
        })
        .expect("the click leaves the dialog open");
    assert_eq!(cx.read(|cx| dialog.read(cx).confirm_label()), EXPORT_LABEL);
    let masked: &'static str = banner_message_selector(MASKED_BANNER).leak();
    assert!(
        cx.debug_bounds(masked).is_some(),
        "the masked notice stays; no risk banner replaces it"
    );
}
