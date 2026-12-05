//! The status pill is the Figma `StatusPill` (6:215): 20 px tall, its hue the HTTP
//! class's own token.

use gpui::{
    InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, div, px,
};
use theme::ActiveTheme;

use super::{StatusPill, http_status_color, http_status_severity};
use crate::color::Severity;
use crate::test_support::{draw_window, init_test};

struct Probe;

impl Render for Probe {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        div().flex().items_start().child(
            div()
                .debug_selector(|| "pill".to_owned())
                .child(StatusPill::new("pill", 200, "200 OK")),
        )
    }
}

#[gpui::test]
fn test_a_status_pill_is_twenty_pixels_tall(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_probe, cx) = cx.add_window_view(|_, _| Probe);
    draw_window(cx);
    let bounds = cx.debug_bounds("pill").expect("the pill is laid out");
    assert_eq!(bounds.size.height, px(20.));
}

#[gpui::test]
fn test_each_http_class_draws_in_its_own_token_on_its_outcome_surface(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        let status = *cx.theme().status();
        assert_eq!(http_status_color(101, cx), status.http_informational);
        assert_eq!(http_status_color(204, cx), status.http_success);
        assert_eq!(http_status_color(302, cx), status.http_redirect);
        assert_eq!(http_status_color(404, cx), status.http_client_error);
        assert_eq!(http_status_color(503, cx), status.http_server_error);
    });
    assert_eq!(http_status_severity(101), None);
    assert_eq!(http_status_severity(200), Some(Severity::Success));
    assert_eq!(http_status_severity(301), Some(Severity::Info));
    assert_eq!(http_status_severity(418), Some(Severity::Warning));
    assert_eq!(http_status_severity(500), Some(Severity::Error));
}
