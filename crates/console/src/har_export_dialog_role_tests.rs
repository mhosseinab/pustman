//! The Export HAR dialog announces itself as a dialog named by its title.

use api_model::SecretValues;
use gpui::{AppContext as _, Div, Element as _, Render as _, Stateful, TestAppContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::HarExportDialog;

#[gpui::test]
fn test_the_export_dialog_has_the_dialog_role(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let weak = workspace.downgrade();
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let path = directory.path().join("pustman-console.har");
    let dialog = cx.update(|_window, cx| {
        cx.new(|cx| HarExportDialog::new(None, Vec::new(), SecretValues::new(), path, weak, cx))
    });
    draw_window(cx);

    let role = cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            let mut root = dialog.render(window, cx).into_any_element();
            root.downcast_mut::<Stateful<Div>>()
                .and_then(|root| root.a11y_role())
        })
    });

    assert_eq!(role, Some(gpui::Role::Dialog));
}
