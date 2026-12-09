//! "Show ping/pong" has one switch, in the log's Filter popover; the Settings tab no
//! longer repeats it in a "Message log" group.

use std::collections::BTreeMap;

use api_model::{Auth, ItemId, WebSocketRequest};
use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};

use super::websocket_settings_tab::setting_group_selector;
use super::{SETTINGS_TAB_INDEX, WebSocketEditor};

#[gpui::test]
fn test_the_settings_tab_has_no_second_ping_pong_switch(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("a tokio runtime");
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
    });
    let request = WebSocketRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        url: String::from("ws://127.0.0.1:9/"),
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request, window, cx));
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.active_tab = SETTINGS_TAB_INDEX;
            cx.notify();
        })
    });
    draw_window(cx);

    // Debug selectors are looked up by `&'static str`.
    let selector = |title: &str| -> &'static str { setting_group_selector(title).leak() };
    assert!(cx.debug_bounds(selector("Closing")).is_some());
    assert!(
        cx.debug_bounds(selector("Message log")).is_none(),
        "ping/pong is switched only from the log's Filter popover"
    );
}
