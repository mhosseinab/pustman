//! Tab inside an open modal: the workspace's `window::FocusNext` / `FocusPrevious`
//! answer a real Tab press, and while the modal holds focus they cycle through its own
//! fields instead of reaching the window behind the scrim.

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, TestAppContext, VisualTestContext, Window, div,
};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use crate::{ModalView, Workspace, init};

/// A modal with two tab stops and no Tab handling of its own.
struct TwoFieldModal {
    focus_handle: FocusHandle,
    first: FocusHandle,
    second: FocusHandle,
}

impl Render for TwoFieldModal {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus_handle)
            .child(div().id("first").track_focus(&self.first).child("First"))
            .child(div().id("second").track_focus(&self.second).child("Second"))
    }
}

impl Focusable for TwoFieldModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for TwoFieldModal {}

impl ModalView for TwoFieldModal {}

/// A view behind the modal with a tab stop of its own: the one Tab must never reach.
struct Behind {
    stop: FocusHandle,
}

impl Render for Behind {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().id("behind").track_focus(&self.stop).child("Behind")
    }
}

fn workspace_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        init(cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(problems.is_empty(), "{problems:?}");
    });
    cx.add_window_view(Workspace::new)
}

#[gpui::test]
fn test_tab_cycles_inside_an_open_modal(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    cx.update(|window, _cx| window.activate_window());
    let behind = cx.update(|_window, cx| {
        cx.new(|cx| Behind {
            stop: cx.focus_handle().tab_index(0).tab_stop(true),
        })
    });
    cx.update(|_window, cx| {
        let status_bar = workspace.read(cx).status_bar().clone();
        status_bar.update(cx, |status_bar, cx| {
            status_bar.add_left_item(behind.clone(), cx)
        });
    });
    let modal = cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, |_window, cx| TwoFieldModal {
                focus_handle: cx.focus_handle(),
                first: cx.focus_handle().tab_index(0).tab_stop(true),
                second: cx.focus_handle().tab_index(0).tab_stop(true),
            });
        });
        workspace
            .read(cx)
            .modal_layer()
            .active_modal::<TwoFieldModal>()
    });
    let modal = modal.expect("the modal opened");
    draw_window(cx);
    let (first, second, outer) = cx.read(|cx| {
        let modal = modal.read(cx);
        (
            modal.first.clone(),
            modal.second.clone(),
            modal.focus_handle.clone(),
        )
    });
    let behind_stop = cx.read(|cx| behind.read(cx).stop.clone());
    cx.update(|window, cx| window.focus(&first, cx));
    draw_window(cx);

    let mut seen = Vec::new();
    for _ in 0..4 {
        cx.simulate_keystrokes("tab");
        draw_window(cx);
        seen.push(cx.update(|window, cx| {
            assert!(!behind_stop.is_focused(window), "Tab escaped the modal");
            assert!(outer.contains_focused(window, cx), "Tab left the modal");
            (first.is_focused(window), second.is_focused(window))
        }));
    }
    assert_eq!(
        seen,
        vec![(false, true), (true, false), (false, true), (true, false)],
        "Tab alternates between the modal's two fields"
    );

    cx.simulate_keystrokes("shift-tab");
    draw_window(cx);
    assert!(cx.update(|window, _cx| second.is_focused(window)));
}
