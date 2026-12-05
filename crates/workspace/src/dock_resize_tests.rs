//! Resizing the docks: the sidebar's and console's edge handles drag and move
//! with the arrow keys, sizes clamp, and a small window shrinks the docks before the
//! center pane collapses.

use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px,
    size,
};
use ui::test_support::{draw_window, init_test, press_key};

use super::{DOCK_KEYBOARD_STEP_PX, MIN_CENTER_WIDTH_PX, dock_resize_selector};
use crate::dock::{MIN_DOCK_SIZE_PX, RAIL_WIDTH_PX};
use crate::{DockPosition, Workspace, init};

fn open_workspace(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
    draw_window(cx);
    (workspace, cx)
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is painted"))
}

fn drag(cx: &mut VisualTestContext, from: gpui::Point<Pixels>, to: gpui::Point<Pixels>) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let midway = point((from.x + to.x) / 2., (from.y + to.y) / 2.);
    cx.simulate_mouse_move(midway, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_dragging_the_sidebar_edge_resizes_the_sidebar(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx, 1280., 800.);
    let handle = bounds(cx, dock_resize_selector(DockPosition::Left));
    let start = handle.center();
    drag(cx, start, point(start.x + px(100.), start.y));

    let dock = bounds(cx, DockPosition::Left.element_id());
    assert!(
        (dock.right() - (start.x + px(100.))).abs() <= px(3.),
        "the sidebar's edge follows the mouse (edge {:?}, mouse {:?})",
        dock.right(),
        start.x + px(100.)
    );
    let stored = cx.read(|cx| workspace.read(cx).left_dock().read(cx).size_px());
    assert!(stored > DockPosition::Left.default_size_px() + 90.);
}

#[gpui::test]
fn test_dragging_the_console_edge_resizes_the_console(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx, 1280., 800.);
    let handle = bounds(cx, dock_resize_selector(DockPosition::Bottom));
    let start = handle.center();
    drag(cx, start, point(start.x, start.y - px(80.)));

    let stored = cx.read(|cx| workspace.read(cx).bottom_dock().read(cx).size_px());
    assert!(
        (stored - (DockPosition::Bottom.default_size_px() + 80.)).abs() <= 3.,
        "dragging the console's top edge up 80 px grows it by 80 px (now {stored})"
    );
}

#[gpui::test]
fn test_arrow_keys_on_a_focused_sidebar_handle_resize_it(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx, 1280., 800.);
    let focus = cx.read(|cx| workspace.read(cx).left_dock().read(cx).resize_focus.clone());
    cx.update(|window, cx| window.focus(&focus, cx));
    draw_window(cx);
    let before = cx.read(|cx| workspace.read(cx).left_dock().read(cx).size_px());
    press_key(cx, "right");
    cx.run_until_parked();
    let after = cx.read(|cx| workspace.read(cx).left_dock().read(cx).size_px());
    assert_eq!(after, before + DOCK_KEYBOARD_STEP_PX);
}

#[gpui::test]
fn test_a_dock_never_drags_below_its_minimum(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx, 1280., 800.);
    let handle = bounds(cx, dock_resize_selector(DockPosition::Left));
    let start = handle.center();
    drag(cx, start, point(px(0.), start.y));
    let stored = cx.read(|cx| workspace.read(cx).left_dock().read(cx).size_px());
    assert_eq!(stored, MIN_DOCK_SIZE_PX);
}

#[gpui::test]
fn test_a_narrow_window_shrinks_the_sidebar_before_the_center_pane(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx, 1280., 800.);
    workspace.update(cx, |workspace, cx| {
        workspace
            .left_dock()
            .update(cx, |dock, cx| dock.set_size_px(600., cx))
    });
    cx.simulate_resize(size(px(800.), px(500.)));
    cx.run_until_parked();
    draw_window(cx);

    let dock = bounds(cx, DockPosition::Left.element_id());
    let window_width = cx.update(|window, _| window.viewport_size().width);
    assert!(
        window_width - dock.right() >= px(MIN_CENTER_WIDTH_PX) - px(1.),
        "the center pane keeps its minimum width ({:?} left)",
        window_width - dock.right()
    );
    assert!(dock.size.width < px(600. - RAIL_WIDTH_PX));

    // The chosen size is kept: a window grown back draws it again.
    cx.simulate_resize(size(px(1600.), px(900.)));
    cx.run_until_parked();
    draw_window(cx);
    let dock = bounds(cx, DockPosition::Left.element_id());
    assert!((dock.size.width - px(600.)).abs() <= px(1.));
}
