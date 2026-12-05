//! The tab context menu: right-click a tab, run Close / Close Other Tabs / Close
//! Tabs to the Right / Close All Tabs; the palette actions act on the active tab; a dirty
//! tab's prompt pauses a bulk close and Cancel leaves the rest open; the menu goes away
//! on Escape, a press outside and a lost window.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Context, Entity, EntityId, IntoElement, Modifiers, MouseButton, ParentElement, Render,
    SharedString, TestAppContext, VisualTestContext, Window,
};
use pustman_actions::tabs::{CloseAllTabs, CloseOtherTabs, CloseTabsToTheRight};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use super::{CLOSE_ALL_ENTRY, CLOSE_ENTRY, CLOSE_OTHERS_ENTRY, CLOSE_RIGHT_ENTRY};
use crate::item::Item;
use crate::{Workspace, init};

/// An item that, when `asks` is set, takes its close over the way an unsaved editor does:
/// it counts the prompt and leaves the answer to the test.
struct TestItem {
    title: &'static str,
    asks: bool,
    prompts: Rc<Cell<usize>>,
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

    fn is_dirty(&self, _cx: &App) -> bool {
        self.asks
    }

    fn can_close(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        if self.asks {
            self.prompts.set(self.prompts.get() + 1);
            return false;
        }
        true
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

/// One tab per `(title, asks)`; returns the ids and the shared prompt counter.
fn add_items(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    items: &[(&'static str, bool)],
) -> (Vec<EntityId>, Rc<Cell<usize>>) {
    let prompts = Rc::new(Cell::new(0));
    let ids = cx.update(|_, cx| {
        let mut ids = Vec::new();
        for (title, asks) in items {
            let item = cx.new(|_| TestItem {
                title,
                asks: *asks,
                prompts: prompts.clone(),
            });
            ids.push(item.entity_id());
            workspace.update(cx, |workspace, cx| {
                workspace
                    .center_pane()
                    .update(cx, |pane, cx| pane.add_tab_item(item, cx));
            });
        }
        ids
    });
    draw_window(cx);
    (ids, prompts)
}

fn open_ids(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<EntityId> {
    cx.read(|cx| workspace.read(cx).center_pane().read(cx).item_ids())
}

fn menu_open(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> bool {
    cx.read(|cx| workspace.read(cx).center_pane().read(cx).is_tab_menu_open())
}

fn activate(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, index: usize) {
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.set_active_index(index, cx));
        });
    });
    draw_window(cx);
}

fn tab_selector(entity_id: EntityId) -> &'static str {
    format!("pane-tab-{entity_id}").leak()
}

fn right_click_tab(cx: &mut VisualTestContext, entity_id: EntityId) {
    let bounds = cx
        .debug_bounds(tab_selector(entity_id))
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
fn test_right_click_close_closes_only_the_clicked_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(&workspace, cx, &[("a", false), ("b", false), ("c", false)]);
    right_click_tab(cx, ids[0]);
    assert!(
        menu_open(&workspace, cx),
        "a right-click opens the tab menu"
    );
    click_entry(cx, CLOSE_ENTRY);
    assert_eq!(open_ids(&workspace, cx), vec![ids[1], ids[2]]);
    assert!(
        !menu_open(&workspace, cx),
        "running an entry closes the menu"
    );
}

#[gpui::test]
fn test_close_other_tabs_keeps_only_the_right_clicked_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(&workspace, cx, &[("a", false), ("b", false), ("c", false)]);
    right_click_tab(cx, ids[1]);
    click_entry(cx, CLOSE_OTHERS_ENTRY);
    assert_eq!(open_ids(&workspace, cx), vec![ids[1]]);
}

#[gpui::test]
fn test_close_tabs_to_the_right_keeps_the_clicked_tab_and_its_left(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(
        &workspace,
        cx,
        &[("a", false), ("b", false), ("c", false), ("d", false)],
    );
    right_click_tab(cx, ids[1]);
    click_entry(cx, CLOSE_RIGHT_ENTRY);
    assert_eq!(open_ids(&workspace, cx), vec![ids[0], ids[1]]);
}

#[gpui::test]
fn test_close_all_tabs_empties_the_pane(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(&workspace, cx, &[("a", false), ("b", false)]);
    right_click_tab(cx, ids[0]);
    click_entry(cx, CLOSE_ALL_ENTRY);
    assert!(open_ids(&workspace, cx).is_empty());
}

#[gpui::test]
fn test_entries_that_would_do_nothing_are_disabled(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(&workspace, cx, &[("only", false)]);
    right_click_tab(cx, ids[0]);
    // Disabled entries are shown but clicking them runs nothing and keeps the menu.
    click_entry(cx, CLOSE_OTHERS_ENTRY);
    click_entry(cx, CLOSE_RIGHT_ENTRY);
    assert_eq!(open_ids(&workspace, cx), vec![ids[0]]);
    assert!(menu_open(&workspace, cx), "a disabled entry does not run");
}

#[gpui::test]
fn test_palette_actions_act_on_the_active_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(
        &workspace,
        cx,
        &[("a", false), ("b", false), ("c", false), ("d", false)],
    );
    activate(&workspace, cx, 2);
    cx.dispatch_action(CloseTabsToTheRight);
    cx.run_until_parked();
    assert_eq!(open_ids(&workspace, cx), vec![ids[0], ids[1], ids[2]]);
    cx.dispatch_action(CloseOtherTabs);
    cx.run_until_parked();
    assert_eq!(open_ids(&workspace, cx), vec![ids[2]]);
    cx.dispatch_action(CloseAllTabs);
    cx.run_until_parked();
    assert!(open_ids(&workspace, cx).is_empty());
}

#[gpui::test]
fn test_cancelled_prompt_stops_a_bulk_close_and_keeps_the_rest_open(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, prompts) = add_items(
        &workspace,
        cx,
        &[("a", false), ("dirty", true), ("c", false), ("d", false)],
    );
    right_click_tab(cx, ids[0]);
    click_entry(cx, CLOSE_ALL_ENTRY);
    assert_eq!(prompts.get(), 1, "the dirty tab asks once");
    // The user cancels: nothing answers the prompt, so its tab and every later one stay.
    assert_eq!(open_ids(&workspace, cx), vec![ids[1], ids[2], ids[3]]);
}

#[gpui::test]
fn test_answered_prompt_resumes_the_bulk_close(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, prompts) = add_items(
        &workspace,
        cx,
        &[("a", false), ("dirty", true), ("c", false)],
    );
    cx.dispatch_action(CloseAllTabs);
    cx.run_until_parked();
    assert_eq!(prompts.get(), 1);
    // Save or Discard: the item closes its own tab, as `EnvEditor` does.
    let dirty = ids[1];
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.close_tab(dirty, cx));
        });
    });
    cx.run_until_parked();
    assert!(
        open_ids(&workspace, cx).is_empty(),
        "the rest close after the answer"
    );
}

#[gpui::test]
fn test_escape_dismisses_the_menu_without_closing_anything(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(&workspace, cx, &[("a", false), ("b", false)]);
    right_click_tab(cx, ids[0]);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!menu_open(&workspace, cx));
    assert_eq!(open_ids(&workspace, cx), ids);
}

#[gpui::test]
fn test_clicking_outside_dismisses_the_menu_without_closing_anything(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(&workspace, cx, &[("a", false), ("b", false)]);
    right_click_tab(cx, ids[0]);
    // Empty space well below the menu: the bottom-left corner of the window.
    let corner = cx.update(|window, _| window.viewport_size());
    let outside = gpui::point(gpui::px(4.), corner.height - gpui::px(4.));
    cx.simulate_click(outside, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        !menu_open(&workspace, cx),
        "a press outside closes the menu"
    );
    assert_eq!(open_ids(&workspace, cx), ids, "and closes no tab");
}

#[gpui::test]
fn test_window_deactivation_dismisses_the_menu(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (ids, _) = add_items(&workspace, cx, &[("a", false), ("b", false)]);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    right_click_tab(cx, ids[0]);
    cx.deactivate_window();
    cx.run_until_parked();
    assert!(!menu_open(&workspace, cx));
}

#[gpui::test]
fn test_shift_f10_on_the_focused_strip_opens_the_active_tabs_menu(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    add_items(&workspace, cx, &[("a", false), ("b", false)]);
    cx.update(|window, cx| {
        let tab_bar = workspace.read(cx).center_pane().read(cx).tab_bar.clone();
        tab_bar.update(cx, |bar, cx| bar.focus(window, cx));
    });
    draw_window(cx);
    cx.simulate_keystrokes("shift-f10");
    cx.run_until_parked();
    assert!(menu_open(&workspace, cx));
}
