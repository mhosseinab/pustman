//! The typed-in-secret hint under the token wraps inside the Auth panel: it used to run
//! on one line past the panel's right border.

use api_model::Auth;
use gpui::{Bounds, Focusable, Pixels, TestAppContext, VisualTestContext, px, size};
use ui::test_support::{draw_window, init_test};

use super::{AuthTab, SECRET_HINT_SELECTOR};

fn bounds(selector: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"))
}

#[gpui::test]
fn test_secret_hint_wraps_inside_the_token_column(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(text_input::init);
    let mut request = crate::new_request::fresh_request();
    request.auth = Auth::Bearer {
        token: None,
        extra: Default::default(),
    };
    let (tab, cx) = cx.add_window_view(|window, cx| AuthTab::new(&request, window, cx));
    // A wide window, as the human's report had it: the panel stops at its maximum
    // width, so the hint is longer than its column wherever the window ends.
    cx.simulate_resize(size(px(1900.), px(1000.)));
    draw_window(cx);
    cx.update(|window, cx| {
        let focus_handle = tab.read(cx).bearer_token_input().read(cx).focus_handle(cx);
        window.focus(&focus_handle, cx);
    });
    draw_window(cx);
    cx.simulate_input("abc123");
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.read(|cx| tab.read(cx).shows_secret_hint()),
        "a typed-in token shows the hint"
    );

    let control = bounds("auth-control-token", cx);
    let label = bounds("auth-label-token", cx);
    let hint = bounds(SECRET_HINT_SELECTOR, cx);
    assert!(
        hint.left() >= control.left() && hint.right() <= control.right(),
        "the hint stays in the token's control column: {hint:?} vs {control:?}"
    );
    assert!(
        hint.size.height >= label.size.height * 1.8,
        "the hint is longer than the column is wide, so it wraps onto more lines \
         instead of running past the panel: {hint:?} vs one line {label:?}"
    );
}
