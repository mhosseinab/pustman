//! Repeated save presses in a read-only workspace show one refusal toast, not a stack.

use gpui::TestAppContext;
use pustman_actions::workspace::Save;
use ui::test_support::{draw_window, init_test};

use super::set_read_only;
use crate::{Workspace, init};

#[gpui::test]
fn test_repeated_read_only_save_presses_keep_one_toast(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_, cx| set_read_only(true, cx));
    draw_window(cx);

    for _ in 0..3 {
        cx.dispatch_action(Save);
        cx.run_until_parked();
    }

    let toasts = cx.read(|cx| workspace.read(cx).toasts().read(cx).len());
    assert_eq!(toasts, 1);
}
