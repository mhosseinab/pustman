//! `palette::Toggle` opens the palette even when the platform reports no active window
//! (Xvfb without a window manager): it falls back to the first open window, and the
//! picker drops from the title bar instead of centring.

use gpui::TestAppContext;
use pustman_actions::palette;
use ui::test_support::{draw_window, init_test};
use workspace::{ModalPlacement, ModalView, Workspace};

use crate::picker::Picker;

use super::{PICKER_TOP_PX, PaletteDelegate};

#[gpui::test]
fn test_toggle_opens_the_palette_in_the_first_window_without_an_active_one(
    cx: &mut TestAppContext,
) {
    cx.update(init_test);
    cx.update(crate::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    draw_window(cx);

    let windows = cx.update(|_, cx| (cx.active_window().is_some(), cx.windows().len()));
    assert_eq!(windows.1, 1, "one window is open");

    cx.update(|_, cx| cx.dispatch_action(&palette::Toggle));
    cx.run_until_parked();

    let picker = cx.read(|cx| {
        workspace.read_with(cx, |workspace, _| {
            workspace
                .modal_layer()
                .active_modal::<Picker<PaletteDelegate>>()
        })
    });
    let picker = picker.expect("the palette opened over the only window");
    let placement = cx.read(|cx| picker.read(cx).placement());
    assert_eq!(placement, ModalPlacement::Top(PICKER_TOP_PX));
}

#[gpui::test]
fn test_target_window_falls_back_to_the_first_window(cx: &mut TestAppContext) {
    cx.update(init_test);
    assert!(
        cx.update(|cx| workspace::target_window(cx)).is_none(),
        "no window, nothing to target"
    );
    cx.update(crate::init);
    let (_workspace, cx) = cx.add_window_view(Workspace::new);
    draw_window(cx);
    let target = cx.update(|_, cx| workspace::target_window(cx));
    assert!(target.is_some(), "the only window is the target");
}
