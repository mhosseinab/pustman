//! The Settings tab's Closing boxes line up with the numeric boxes above them.

use std::collections::BTreeMap;

use api_model::{Auth, ItemId, WebSocketRequest};
use gpui::TestAppContext;
use ui::components::form_field::FormField;
use ui::test_support::{draw_window, init_test};

use super::{
    SETTINGS_CLOSE_CODE_SELECTOR, SETTINGS_CLOSE_REASON_SELECTOR, SETTINGS_TAB_INDEX,
    WebSocketEditor,
};

#[gpui::test]
fn test_the_closing_boxes_share_the_numeric_boxes_edges(cx: &mut TestAppContext) {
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

    let numeric: &'static str =
        FormField::box_selector("websocket-settings-handshake-timeout").leak();
    let numeric = cx.debug_bounds(numeric).expect("the timeout box is drawn");
    for selector in [SETTINGS_CLOSE_CODE_SELECTOR, SETTINGS_CLOSE_REASON_SELECTOR] {
        let closing = cx.debug_bounds(selector).expect("the closing box is drawn");
        assert_eq!(closing.left(), numeric.left(), "{selector}: left edge");
        assert_eq!(closing.right(), numeric.right(), "{selector}: right edge");
    }
}
