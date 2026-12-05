//! The tab strip at the window's right edge: with more tabs than fit, the tabs
//! shrink and then scroll, and the "+" stays whole after them — never painted over a
//! tab's title, never pushed past the window.

use gpui::{
    App, Bounds, Context, ElementId, Entity, EntityId, IntoElement, ParentElement, Pixels, Render,
    SharedString, TestAppContext, VisualTestContext, Window, px, size,
};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use crate::item::Item;
use crate::new_menu::NEW_MENU_BUTTON;
use crate::{Workspace, init};

struct TitledItem(&'static str);

impl Render for TitledItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child(Label::new(self.0))
    }
}

impl Item for TitledItem {
    fn tab_title(&self, _cx: &App) -> SharedString {
        SharedString::from(self.0)
    }
}

fn workspace_at(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.simulate_resize(size(px(width), px(height)));
    (workspace, cx)
}

fn open_tabs(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    count: usize,
) -> Vec<EntityId> {
    let ids = cx.update(|_, cx| {
        (0..count)
            .map(|_| {
                let item = cx.new(|_| TitledItem("Untitled GraphQL Request"));
                let id = item.entity_id();
                workspace.update(cx, |workspace, cx| {
                    workspace
                        .center_pane()
                        .update(cx, |pane, cx| pane.add_tab_item(item, cx));
                });
                id
            })
            .collect()
    });
    draw_window(cx);
    // The scroll to the active tab lands in the frame after the one that measured it.
    draw_window(cx);
    ids
}

fn tab_bounds(cx: &mut VisualTestContext, id: EntityId) -> Bounds<Pixels> {
    let selector = ElementId::from(("pane-tab", id)).to_string();
    cx.debug_bounds(Box::leak(selector.into_boxed_str()))
        .expect("the tab is drawn")
}

fn window_width(cx: &mut VisualTestContext) -> Pixels {
    cx.update(|window, _| window.viewport_size().width)
}

#[gpui::test]
fn test_no_tab_reaches_under_the_new_tab_button_at_840_px(cx: &mut TestAppContext) {
    for count in [3, 8] {
        let (workspace, cx) = workspace_at(cx, 840., 496.);
        let ids = open_tabs(&workspace, cx, count);
        let plus = cx.debug_bounds(NEW_MENU_BUTTON).expect("the + is drawn");
        for id in ids {
            let tab = tab_bounds(cx, id);
            // A tab scrolled out of view still has bounds; it must sit left of "+" or be
            // clipped by the strip — what is drawn never overlaps "+".
            let strip = workspace.read_with(cx, |workspace, cx| {
                workspace
                    .center_pane()
                    .read(cx)
                    .tab_bar
                    .read(cx)
                    .scroll_handle()
                    .bounds()
            });
            let visible_right = tab.right().min(strip.right());
            let visible_left = tab.left().max(strip.left());
            assert!(
                visible_left >= visible_right || visible_right <= plus.left(),
                "{count} tabs: tab {tab:?} draws under + {plus:?}"
            );
        }
    }
}

#[gpui::test]
fn test_the_new_tab_button_stays_inside_the_window_with_many_tabs(cx: &mut TestAppContext) {
    for (width, height) in [(840., 496.), (720., 480.)] {
        let (workspace, cx) = workspace_at(cx, width, height);
        open_tabs(&workspace, cx, 8);
        let plus = cx.debug_bounds(NEW_MENU_BUTTON).expect("the + is drawn");
        assert!(
            plus.right() <= window_width(cx),
            "at {width} px the + {plus:?} is inside the window"
        );
    }
}

#[gpui::test]
fn test_the_tab_opened_last_is_scrolled_into_view(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_at(cx, 840., 496.);
    let ids = open_tabs(&workspace, cx, 12);
    let last = *ids.last().expect("tabs were opened");
    let tab = tab_bounds(cx, last);
    let strip = workspace.read_with(cx, |workspace, cx| {
        workspace
            .center_pane()
            .read(cx)
            .tab_bar
            .read(cx)
            .scroll_handle()
            .bounds()
    });
    assert!(
        tab.left() >= strip.left() && tab.right() <= strip.right(),
        "the active tab {tab:?} is fully inside the strip {strip:?}"
    );
    let plus = cx.debug_bounds(NEW_MENU_BUTTON).expect("the + is drawn");
    assert!(tab.right() <= plus.left(), "the active tab ends before +");
}

#[gpui::test]
fn test_a_tab_opened_into_a_full_strip_is_scrolled_into_view(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_at(cx, 840., 496.);
    open_tabs(&workspace, cx, 3);
    let ids = open_tabs(&workspace, cx, 9);
    let last = *ids.last().expect("tabs were opened");
    let tab = tab_bounds(cx, last);
    let plus = cx.debug_bounds(NEW_MENU_BUTTON).expect("the + is drawn");
    assert!(
        tab.right() <= plus.left() && tab.right() <= window_width(cx),
        "the newest tab {tab:?} is in view before + {plus:?}"
    );
}
