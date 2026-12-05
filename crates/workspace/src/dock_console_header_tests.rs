//! The open console's header (board 24:4097): the same 24 px bar as its collapsed strip.

use gpui::{FocusHandle, Focusable, TestAppContext, Window, px};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use crate::dock::{dock_header_selector, dock_hide_selector};
use crate::{DockPosition, Panel, Workspace, init};

struct ConsolePanel {
    focus_handle: FocusHandle,
}

impl Render for ConsolePanel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus_handle)
    }
}

impl Focusable for ConsolePanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Panel for ConsolePanel {
    fn panel_id(&self) -> &'static str {
        "console"
    }

    fn title(&self, _cx: &App) -> SharedString {
        SharedString::new_static("Console")
    }

    fn icon(&self) -> IconName {
        IconName::Terminal
    }

    fn position(&self, _cx: &App) -> DockPosition {
        DockPosition::Bottom
    }
}

#[gpui::test]
fn test_the_open_console_header_is_a_24_px_bar_with_its_hide_action(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|_window, cx| {
        cx.new(|cx| ConsolePanel {
            focus_handle: cx.focus_handle(),
        })
    });
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel, window, cx)
        });
    });
    draw_window(cx);

    let header = cx
        .debug_bounds(dock_header_selector(DockPosition::Bottom).leak())
        .expect("the open console draws its header");
    assert_eq!(header.size.height, px(24.), "the header is the 24 px bar");
    assert!(
        cx.debug_bounds(dock_hide_selector(DockPosition::Bottom).leak())
            .is_some(),
        "the bar keeps the hide action"
    );
}
