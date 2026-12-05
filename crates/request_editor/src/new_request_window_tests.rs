//! The "new tab" actions open their tab even when the platform reports no active
//! window (Xvfb without a window manager): they fall back to the first open window
//! (`workspace::target_window`), like every other app-level opener.

use gpui::{Action, TestAppContext};
use pustman_actions::workspace::{
    NewGraphQlRequest, NewRequest, NewSocketIoRequest, NewWebSocketRequest,
};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

fn tab_count_after(action: &dyn Action, cx: &mut TestAppContext) -> usize {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    draw_window(cx);
    // Never activated: like an Xvfb window with no window manager.
    assert!(cx.update(|_, cx| cx.active_window().is_none()));

    cx.update(|_, cx| cx.dispatch_action(action));
    cx.run_until_parked();
    draw_window(cx);
    cx.read(|cx| workspace.read(cx).center_pane().read(cx).item_ids().len())
}

#[gpui::test]
fn test_new_request_opens_a_tab_without_an_active_window(cx: &mut TestAppContext) {
    assert_eq!(tab_count_after(&NewRequest, cx), 1);
}

#[gpui::test]
fn test_new_websocket_opens_a_tab_without_an_active_window(cx: &mut TestAppContext) {
    assert_eq!(tab_count_after(&NewWebSocketRequest, cx), 1);
}

#[gpui::test]
fn test_new_socketio_opens_a_tab_without_an_active_window(cx: &mut TestAppContext) {
    assert_eq!(tab_count_after(&NewSocketIoRequest, cx), 1);
}

#[gpui::test]
fn test_new_graphql_opens_a_tab_without_an_active_window(cx: &mut TestAppContext) {
    assert_eq!(tab_count_after(&NewGraphQlRequest, cx), 1);
}
