//! The body gutter as board 20:6509 draws it: the line number sits 12 px in from the
//! row's left edge and the code starts 12 px after the number.

use std::sync::Arc;

use gpui::{ElementId, TestAppContext};
use http_engine::{Header, Response, ResponseBody};
use ui::test_support::{draw_window, init_test};

use super::BodyView;
use crate::child_id;

/// `debug_bounds` keys on `'static` strings; the selectors are built at run time.
fn leak(selector: String) -> &'static str {
    Box::leak(selector.into_boxed_str())
}

#[gpui::test]
fn test_gutter_pads_twelve_before_and_after_the_line_number(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (view, cx) = cx.add_window_view(|_, cx| BodyView::new(cx));
    let mut response = Response::new(200, "OK", ResponseBody::Bytes(b"{\"ok\": true}".to_vec()));
    response.headers = vec![Header::new("content-type", "application/json")];
    view.update(cx, |view, cx| view.set_body(Arc::new(response), cx));
    cx.run_until_parked();
    draw_window(cx);

    let base = ElementId::from(("body-view", view.entity_id()));
    let line = child_id(&base, "line-0");
    let row = cx
        .debug_bounds(leak(line.to_string()))
        .expect("the first line is painted");
    let number = cx
        .debug_bounds(leak(child_id(&line, "number").to_string()))
        .expect("the line number is painted");
    let code = cx
        .debug_bounds(leak(child_id(&line, "code").to_string()))
        .expect("the code is painted");

    let padding = f32::from(number.left() - row.left());
    let gap = f32::from(code.left() - number.right());
    assert!(
        (padding - 12.).abs() < 0.5,
        "gutter padding is 12 px: {padding}"
    );
    assert!(
        (gap - 12.).abs() < 0.5,
        "number-to-code gap is 12 px: {gap}"
    );
}
