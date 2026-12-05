//! The body toolbar follows the Figma board "Response — 200 OK" (20:6509): the
//! "Lines a–b of N" readout sits right after the mode switch, not beside the formatter
//! at the far right.

use std::sync::Arc;

use gpui::TestAppContext;
use http_engine::{Response, ResponseBody};
use ui::SEGMENTED_TRACK_SELECTOR;
use ui::test_support::{draw_window, init_test};

use crate::body_view::{BodyView, LINE_RANGE_SELECTOR};

#[gpui::test]
fn test_the_line_readout_sits_beside_the_mode_switch(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (view, cx) = cx.add_window_view(|_, cx| BodyView::new(cx));
    let response = Response::new(
        200,
        "OK",
        ResponseBody::Bytes(b"line one\nline two\nline three".to_vec()),
    );
    view.update(cx, |view, cx| view.set_body(Arc::new(response), cx));
    cx.run_until_parked();
    draw_window(cx);
    draw_window(cx);

    let track = cx
        .debug_bounds(SEGMENTED_TRACK_SELECTOR)
        .expect("the mode switch is drawn");
    let readout = cx
        .debug_bounds(LINE_RANGE_SELECTOR)
        .expect("the line readout is drawn");
    let gap = readout.left() - track.right();
    assert!(
        gap >= gpui::px(0.) && gap <= gpui::px(16.),
        "the readout follows the mode switch closely: track {track:?}, readout {readout:?}"
    );
}
