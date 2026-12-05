//! A dock that rests hidden never shows the strip: toggling moves between hidden and
//! full height, and a saved folded layout from before reads as hidden.

use gpui::{AppContext as _, TestAppContext};

use crate::dock::{Dock, DockPosition};

#[gpui::test]
fn test_a_dock_resting_hidden_toggles_between_hidden_and_open(cx: &mut TestAppContext) {
    let dock = cx.new(|cx| Dock::new(DockPosition::Bottom, cx));
    dock.update(cx, |dock, cx| dock.rest_hidden(cx));
    cx.read(|cx| {
        assert_eq!(
            (dock.read(cx).is_open(), dock.read(cx).is_collapsed()),
            (false, false)
        )
    });
    dock.update(cx, |dock, cx| dock.toggle(cx));
    cx.read(|cx| {
        assert_eq!(
            (dock.read(cx).is_open(), dock.read(cx).is_collapsed()),
            (true, false)
        )
    });
    dock.update(cx, |dock, cx| dock.toggle(cx));
    cx.read(|cx| {
        assert_eq!(
            (dock.read(cx).is_open(), dock.read(cx).is_collapsed()),
            (false, false)
        )
    });
}

#[gpui::test]
fn test_a_saved_folded_layout_opens_hidden_on_a_dock_resting_hidden(cx: &mut TestAppContext) {
    for rest_first in [true, false] {
        let dock = cx.new(|cx| Dock::new(DockPosition::Bottom, cx));
        if rest_first {
            dock.update(cx, |dock, cx| dock.rest_hidden(cx));
        }
        dock.update(cx, |dock, cx| dock.apply_saved_layout(true, true, 240., cx));
        if !rest_first {
            dock.update(cx, |dock, cx| dock.rest_hidden(cx));
        }
        cx.read(|cx| {
            assert_eq!(
                (dock.read(cx).is_open(), dock.read(cx).is_collapsed()),
                (false, false),
                "a folded saved layout reads as hidden (rest first: {rest_first})"
            )
        });
    }
}
