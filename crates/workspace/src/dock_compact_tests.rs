//! Small windows: at the minimum window size nothing draws past the window's edge,
//! the title bar compacts, and a window too narrow for the sidebar folds it to its rail
//! and restores it when the window grows again.

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use ui::test_support::{draw_window, init_test};

use crate::status_bar::{LEFT_ITEMS_SELECTOR, RIGHT_ITEMS_SELECTOR};
use crate::title_bar::{APP_TITLE_BAR_SELECTOR, SEARCH_SELECTOR, SWITCHER_SELECTOR};
use crate::{DockPosition, Workspace, init};

const MIN_WIDTH: f32 = 720.;
const MIN_HEIGHT: f32 = 480.;

fn open_workspace(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    resize(cx, width, height);
    (workspace, cx)
}

fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_at_the_minimum_window_size_no_shell_element_exceeds_the_window(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx, MIN_WIDTH, MIN_HEIGHT);
    let viewport = cx.update(|window, _| window.viewport_size());
    for selector in [
        APP_TITLE_BAR_SELECTOR,
        SEARCH_SELECTOR,
        SWITCHER_SELECTOR,
        DockPosition::Left.element_id(),
        "dock-rail",
        crate::status_bar::STATUS_BAR_ID,
        LEFT_ITEMS_SELECTOR,
        RIGHT_ITEMS_SELECTOR,
    ] {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is painted"));
        assert!(
            bounds.origin.x >= px(0.)
                && bounds.origin.y >= px(0.)
                && bounds.right() <= viewport.width + px(0.5)
                && bounds.bottom() <= viewport.height + px(0.5),
            "{selector} stays inside the {viewport:?} window (bounds {bounds:?})"
        );
    }
}

#[gpui::test]
fn test_a_compact_window_shrinks_the_title_bar_search_to_its_icon(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx, 1280., 800.);
    let wide = cx.debug_bounds(SEARCH_SELECTOR).expect("search is painted");
    resize(cx, MIN_WIDTH, MIN_HEIGHT);
    let compact = cx.debug_bounds(SEARCH_SELECTOR).expect("search is painted");
    assert!(
        compact.size.width < px(40.),
        "compact search is an icon ({compact:?})"
    );
    assert!(
        wide.size.width > px(300.),
        "a wide window keeps the full box ({wide:?})"
    );
}

#[gpui::test]
fn test_a_window_too_narrow_for_the_sidebar_folds_it_and_restores_it(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx, 1280., 800.);
    assert!(cx.debug_bounds(DockPosition::Left.element_id()).is_some());

    resize(cx, 600., 400.);
    assert!(
        cx.debug_bounds(DockPosition::Left.element_id()).is_none(),
        "the sidebar folds to its rail"
    );
    assert!(cx.debug_bounds("dock-rail").is_some(), "the rail stays");
    let still_open = cx.read(|cx| workspace.read(cx).left_dock().read(cx).is_open());
    assert!(still_open, "the user's choice to show the sidebar is kept");

    resize(cx, 1280., 800.);
    assert!(
        cx.debug_bounds(DockPosition::Left.element_id()).is_some(),
        "a window grown back shows the sidebar again"
    );
}
