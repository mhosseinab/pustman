//! Tab and Shift-Tab walk the tab stops through the real default keymap: GPUI does not
//! move focus on Tab by itself, so the binding to `window::FocusNext` is what makes a
//! real key press reach the next field.

#![allow(clippy::expect_used)]

use gpui::{Entity, FocusHandle, Focusable, TestAppContext, VisualTestContext};
use pustman::StoreLocation;
use pustman_actions::workspace::NewRequest;
use request_editor::RequestEditor;
use ui::test_support::draw_window;
use workspace::Workspace;

/// The app on its real init order, with one new request tab open and its URL focused.
fn editor_with_url_focused(
    cx: &mut TestAppContext,
) -> (Entity<RequestEditor>, FocusHandle, &mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::InMemory));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| pustman::StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);
    cx.dispatch_action(NewRequest);
    cx.run_until_parked();
    draw_window(cx);

    let editor = cx
        .read(|cx| {
            workspace.read_with(cx, |workspace, cx| {
                workspace
                    .center_pane()
                    .read(cx)
                    .active_item()
                    .and_then(|item| item.to_any_view().downcast::<RequestEditor>().ok())
            })
        })
        .expect("NewRequest opens a request editor");
    let url = cx.read(|cx| {
        editor
            .read(cx)
            .url_bar()
            .read(cx)
            .url_input()
            .focus_handle(cx)
    });
    cx.update(|window, cx| window.focus(&url, cx));
    draw_window(cx);
    assert!(cx.update(|window, _cx| url.is_focused(window)));
    (editor, url, cx)
}

#[gpui::test]
fn test_tab_moves_focus_off_the_url_and_shift_tab_brings_it_back(cx: &mut TestAppContext) {
    let (editor, url, cx) = editor_with_url_focused(cx);

    cx.simulate_keystrokes("tab");
    draw_window(cx);
    let (url_focused, in_editor) = cx.update(|window, cx| {
        (
            url.is_focused(window),
            editor.focus_handle(cx).contains_focused(window, cx),
        )
    });
    assert!(!url_focused, "Tab leaves the URL field");
    assert!(in_editor, "Tab lands on the editor's next field");

    cx.simulate_keystrokes("shift-tab");
    draw_window(cx);
    assert!(
        cx.update(|window, _cx| url.is_focused(window)),
        "Shift-Tab goes back to the URL field"
    );
}
