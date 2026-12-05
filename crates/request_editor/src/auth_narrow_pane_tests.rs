//! In a narrow pane the Auth tab's sentences wrap across the control column instead of
//! running past the panel or being squeezed between buttons.

use api_model::{Auth, JwtBearerAuth};
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, px, size};
use http_engine::FakeTransport;
use ui::test_support::{draw_window, init_test};

use super::AuthTab;
use crate::oauth2_form::tests::{WORKSPACE_KEY, client_credentials, open_editor};
use crate::oauth2_form::{OAUTH2_CONFIRM_CLEAR_SELECTOR, OAUTH2_STATUS_SELECTOR};

/// Narrower than the Auth panel's maximum width, as a split pane leaves it.
const NARROW_WINDOW: f32 = 640.;

fn bounds(selector: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"))
}

#[gpui::test]
fn test_clear_confirmation_takes_the_full_column_above_its_buttons(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let opened = open_editor(cx, &transport, client_credentials(), Some(WORKSPACE_KEY));
    let (tab, cx) = (opened.tab, opened.cx);
    cx.simulate_resize(size(px(NARROW_WINDOW), px(900.)));
    draw_window(cx);
    tab.update_in(cx, |tab, window, cx| tab.ask_clear_oauth2_token(window, cx));
    cx.run_until_parked();
    draw_window(cx);

    let message = bounds(OAUTH2_CONFIRM_CLEAR_SELECTOR, cx);
    let status = bounds(OAUTH2_STATUS_SELECTOR, cx);
    assert!(
        message.size.width >= status.size.width * 0.95,
        "the confirmation spans the control column, not a sliver between the buttons: \
         {message:?} vs the column's status line {status:?}"
    );
    assert!(
        message.right() <= status.right() + px(1.),
        "the confirmation stays inside the column: {message:?} vs {status:?}"
    );
}

#[gpui::test]
fn test_jwt_header_hint_wraps_in_a_narrow_pane(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(text_input::init);
    let mut request = crate::new_request::fresh_request();
    request.auth = Auth::JwtBearer(JwtBearerAuth::default());
    let (_tab, cx) = cx.add_window_view(|window, cx| AuthTab::new(&request, window, cx));
    cx.simulate_resize(size(px(NARROW_WINDOW), px(900.)));
    draw_window(cx);

    let control = bounds("auth-control-header", cx);
    let hint = bounds("auth-under-header", cx);
    let label = bounds("auth-label-header", cx);
    assert!(
        hint.left() >= control.left() && hint.right() <= control.right() + px(1.),
        "the header hint stays in the control column: {hint:?} vs {control:?}"
    );
    assert!(
        hint.size.height >= label.size.height * 1.8,
        "the hint is longer than the narrow column, so it wraps: {hint:?} vs one line {label:?}"
    );
}
