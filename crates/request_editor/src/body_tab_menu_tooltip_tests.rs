//! The Body tab's mode and raw-language picker triggers hide their hover tooltip
//! while their own menu is open, as the Auth tab's do.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Body, HttpRequest, RawLanguage};
use gpui::{Modifiers, Point, TestAppContext, VisualTestContext, point, px};
use ui::components::tooltip::TOOLTIP_SELECTOR;
use ui::test_support::{draw_window, init_test, press_key};

use super::{BODY_LANGUAGE_SELECTOR, BODY_MODE_SELECTOR};
use crate::RequestEditor;

/// Longer than GPUI's tooltip show delay (500 ms).
const PAST_TOOLTIP_DELAY: Duration = Duration::from_millis(600);

fn raw_json_request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.body = Body::Raw {
        language: RawLanguage::Json,
        text: String::from("{\"a\":1}"),
        extra: BTreeMap::new(),
    };
    request
}

fn open_body_tab(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (_editor, cx) =
        cx.add_window_view(|window, cx| RequestEditor::new(raw_json_request(), window, cx));
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    let tab = cx
        .debug_bounds("request-tab-body")
        .expect("the Body tab is in the request tab strip");
    cx.simulate_click(tab.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    cx
}

fn tooltip_after_hovering(cx: &mut VisualTestContext, point: Point<gpui::Pixels>) -> bool {
    cx.simulate_mouse_move(point, None, Modifiers::none());
    draw_window(cx);
    cx.executor().advance_clock(PAST_TOOLTIP_DELAY);
    cx.run_until_parked();
    draw_window(cx);
    cx.debug_bounds(TOOLTIP_SELECTOR).is_some()
}

fn tooltip_tracks_the_menu(
    cx: &mut VisualTestContext,
    control_selector: &'static str,
    entry_selector: &'static str,
) {
    let control = cx
        .debug_bounds(control_selector)
        .unwrap_or_else(|| panic!("{control_selector} is on screen"));
    let trigger = point(control.left() + px(12.), control.center().y);
    assert!(
        tooltip_after_hovering(cx, trigger),
        "the {control_selector} trigger explains itself on hover"
    );

    cx.simulate_click(trigger, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(entry_selector).is_some(),
        "clicking the {control_selector} trigger opens its menu"
    );
    assert!(
        !tooltip_after_hovering(cx, trigger),
        "the {control_selector} tooltip hides while its own menu is open"
    );

    press_key(cx, "escape");
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        tooltip_after_hovering(cx, trigger),
        "the {control_selector} tooltip comes back once its menu is gone"
    );
}

#[gpui::test]
fn test_the_body_mode_tooltip_hides_while_its_menu_is_open(cx: &mut TestAppContext) {
    let cx = open_body_tab(cx);
    tooltip_tracks_the_menu(cx, BODY_MODE_SELECTOR, "x-www-form-urlencoded");
}

#[gpui::test]
fn test_the_raw_language_tooltip_hides_while_its_menu_is_open(cx: &mut TestAppContext) {
    let cx = open_body_tab(cx);
    tooltip_tracks_the_menu(cx, BODY_LANGUAGE_SELECTOR, "JavaScript");
}
