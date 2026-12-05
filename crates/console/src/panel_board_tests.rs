//! The Console boards (Figma page "08 Console"): the 224 x 24 text filter (24:4097), the
//! fixed size column, and the expanded entry's summary (24:4764) — the method with the
//! full URL, and the response's status line with its time and size.

use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext, px};
use ui::test_support::{draw_window, init_test};

use super::{
    ConsolePanel, REQUEST_SECTION_SELECTOR, RESPONSE_SECTION_SELECTOR, TEXT_FILTER_SELECTOR,
    request_line, response_status_line,
};
use crate::{ConsoleEntry, ConsoleLevel, ConsoleStore};

fn created_entry() -> ConsoleEntry {
    ConsoleEntry {
        level: ConsoleLevel::Info,
        protocol: "http".to_string(),
        method: Some(api_model::Method::Post),
        url: "https://api.test/v1/orders".to_string(),
        status: Some(201),
        time: Some(Duration::from_millis(211)),
        size: Some(312),
        raw_request: "POST /v1/orders HTTP/1.1\r\ncontent-type: application/json\r\n\r\n"
            .to_string(),
        raw_response: "HTTP/1.1 201 Created\r\n\r\n{}".to_string(),
    }
}

fn console_panel(cx: &mut TestAppContext) -> (Entity<ConsolePanel>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    cx.add_window_view(ConsolePanel::new)
}

#[gpui::test]
async fn test_the_text_filter_box_is_224_by_24(cx: &mut TestAppContext) {
    let (_panel, cx) = console_panel(cx);
    draw_window(cx);
    let filter = cx
        .debug_bounds(TEXT_FILTER_SELECTOR)
        .expect("the text filter is drawn");
    assert_eq!(filter.size.width, px(224.), "the board's filter width");
    assert_eq!(filter.size.height, px(24.), "the board's filter height");
}

#[gpui::test]
async fn test_an_expanded_entry_names_its_request_and_response_summary(cx: &mut TestAppContext) {
    let entry = created_entry();
    assert_eq!(request_line(&entry), "POST https://api.test/v1/orders");
    assert_eq!(
        response_status_line(&entry),
        "201 Created \u{b7} 211 ms \u{b7} 312 B"
    );

    let (panel, cx) = console_panel(cx);
    cx.update(|_, cx| ConsoleStore::push(cx, entry));
    cx.run_until_parked();
    panel.update(cx, |panel, cx| panel.toggle_expanded(0, cx));
    draw_window(cx);
    assert!(
        cx.debug_bounds(REQUEST_SECTION_SELECTOR).is_some(),
        "the Request section is drawn"
    );
    assert!(
        cx.debug_bounds(RESPONSE_SECTION_SELECTOR).is_some(),
        "the Response section is drawn"
    );
}
