//! At the minimum window size the request tab strip scrolls instead of running its
//! last tab under the Cookies link: the selected tab is brought fully into view.

use gpui::{AppContext, Modifiers, TestAppContext, px, size};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::COOKIES_LINK_SELECTOR;
use crate::RequestEditor;

#[gpui::test]
fn test_the_selected_tab_never_sits_under_the_cookies_link_at_720_by_480(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.simulate_resize(size(px(720.), px(480.)));
    cx.update(|window, cx| {
        let editor =
            cx.new(|cx| RequestEditor::new(crate::new_request::fresh_request(), window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor, cx))
        });
    });
    cx.run_until_parked();
    draw_window(cx);

    let settings = cx
        .debug_bounds("request-tab-settings")
        .expect("the Settings tab is laid out");
    cx.simulate_click(settings.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    let settings = cx
        .debug_bounds("request-tab-settings")
        .expect("the Settings tab is laid out");
    let cookies = cx
        .debug_bounds(COOKIES_LINK_SELECTOR)
        .expect("the Cookies link is drawn");
    assert!(
        settings.right() <= cookies.left(),
        "the selected tab ends before the Cookies link: tab {settings:?}, link {cookies:?}"
    );
}
