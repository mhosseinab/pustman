//! Pinning from the UI: the tab menu's Pin Tab entry pins the right-clicked tab (it moves
//! first and the close commands leave it), Unpin Tab undoes it, and the
//! `tabs::TogglePinTab` action — the palette's and Shift-F10's path — pins the active tab.

use gpui::{
    App, Context, Entity, EntityId, IntoElement, Modifiers, MouseButton, ParentElement, Render,
    SharedString, TestAppContext, VisualTestContext, Window,
};
use pustman_actions::tabs::TogglePinTab;
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use super::{CLOSE_ALL_ENTRY, PIN_ENTRY, UNPIN_ENTRY};
use crate::item::Item;
use crate::{Workspace, init};

struct TestItem {
    title: &'static str,
}

impl Render for TestItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child(Label::new(self.title))
    }
}

impl Item for TestItem {
    fn tab_title(&self, _cx: &App) -> SharedString {
        SharedString::from(self.title)
    }
}

fn workspace_with_tabs<'a>(
    cx: &'a mut TestAppContext,
    titles: &[&'static str],
) -> (Entity<Workspace>, Vec<EntityId>, &'a mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        init(cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(problems.is_empty(), "{problems:?}");
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let ids = cx.update(|_, cx| {
        titles
            .iter()
            .map(|title| {
                let item = cx.new(|_| TestItem { title });
                let id = item.entity_id();
                workspace.update(cx, |workspace, cx| {
                    workspace
                        .center_pane()
                        .update(cx, |pane, cx| pane.add_tab_item(item, cx));
                });
                id
            })
            .collect::<Vec<_>>()
    });
    draw_window(cx);
    (workspace, ids, cx)
}

fn open_ids(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<EntityId> {
    cx.read(|cx| workspace.read(cx).center_pane().read(cx).item_ids())
}

fn is_pinned(workspace: &Entity<Workspace>, id: EntityId, cx: &VisualTestContext) -> bool {
    cx.read(|cx| workspace.read(cx).center_pane().read(cx).is_pinned(id))
}

fn right_click_tab(cx: &mut VisualTestContext, id: EntityId) {
    let bounds = cx
        .debug_bounds(format!("pane-tab-{id}").leak())
        .expect("the tab is on screen");
    cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(bounds.center(), MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn click_entry(cx: &mut VisualTestContext, label: &'static str) {
    let bounds = cx.debug_bounds(label).expect("the menu shows the entry");
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn pin_tab_in_the_tab_menu_pins_the_clicked_tab_and_close_all_keeps_it(cx: &mut TestAppContext) {
    let (workspace, ids, cx) = workspace_with_tabs(cx, &["a", "b", "c"]);

    right_click_tab(cx, ids[2]);
    click_entry(cx, PIN_ENTRY);

    assert!(
        is_pinned(&workspace, ids[2], cx),
        "the clicked tab is pinned"
    );
    assert_eq!(
        open_ids(&workspace, cx)[0],
        ids[2],
        "a pinned tab sorts first"
    );

    right_click_tab(cx, ids[0]);
    click_entry(cx, CLOSE_ALL_ENTRY);
    assert_eq!(open_ids(&workspace, cx), vec![ids[2]], "Close All keeps it");
}

#[gpui::test]
fn unpin_tab_in_the_tab_menu_unpins_a_pinned_tab(cx: &mut TestAppContext) {
    let (workspace, ids, cx) = workspace_with_tabs(cx, &["a", "b"]);
    right_click_tab(cx, ids[1]);
    click_entry(cx, PIN_ENTRY);

    right_click_tab(cx, ids[1]);
    click_entry(cx, UNPIN_ENTRY);

    assert!(!is_pinned(&workspace, ids[1], cx));
}

#[gpui::test]
fn the_toggle_pin_action_pins_and_unpins_the_active_tab(cx: &mut TestAppContext) {
    let (workspace, ids, cx) = workspace_with_tabs(cx, &["a", "b"]);
    let active = cx
        .read(|cx| {
            workspace
                .read(cx)
                .center_pane()
                .read(cx)
                .active_item()
                .map(|item| item.entity_id())
        })
        .expect("a tab is active");
    assert!(ids.contains(&active));

    cx.dispatch_action(TogglePinTab);
    cx.run_until_parked();
    assert!(
        is_pinned(&workspace, active, cx),
        "the action pinned the active tab"
    );

    cx.dispatch_action(TogglePinTab);
    cx.run_until_parked();
    assert!(
        !is_pinned(&workspace, active, cx),
        "a second press unpins it"
    );
}
