//! ws-polish (Figma 106:2510, 106:3760): the composer toolbar sits above the editor, and
//! the Disconnect popover hangs under its button without covering the tab row.

use api_model::{Auth, ItemId, WebSocketRequest};
use gpui::TestAppContext;
use std::collections::BTreeMap;
use ui::test_support::{draw_window, init_test};

use super::{
    COMPOSER_EDITOR_SELECTOR, COMPOSER_TOOLBAR_SELECTOR, ConnectionState,
    DISCONNECT_POPOVER_SELECTOR, WebSocketEditor,
};

fn request() -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        url: String::from("ws://127.0.0.1:1/"),
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

#[gpui::test]
fn test_composer_toolbar_sits_above_the_editor(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (_editor, cx) =
        cx.add_window_view(|window, cx| WebSocketEditor::new(request(), window, cx));
    draw_window(cx);
    let toolbar = cx
        .debug_bounds(COMPOSER_TOOLBAR_SELECTOR)
        .expect("the toolbar is drawn");
    let editor = cx
        .debug_bounds(COMPOSER_EDITOR_SELECTOR)
        .expect("the editor is drawn");
    assert!(
        toolbar.bottom() <= editor.top(),
        "the toolbar {toolbar:?} ends above the editor {editor:?}"
    );
}

#[gpui::test]
fn test_disconnect_popover_hangs_below_the_tab_row(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request(), window, cx));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_state(ConnectionState::Connected { protocol: None }, cx);
            editor.open_disconnect(window, cx);
        })
    });
    draw_window(cx);
    let popover = cx
        .debug_bounds(DISCONNECT_POPOVER_SELECTOR)
        .expect("the popover is drawn");
    let toolbar = cx
        .debug_bounds(COMPOSER_TOOLBAR_SELECTOR)
        .expect("the toolbar is drawn");
    // The popover sits under the URL row; the tab row above the toolbar stays visible
    // to its left, so its left edge is right of the window's half.
    assert!(
        popover.top() < toolbar.top(),
        "the popover hangs from the URL row: {popover:?}"
    );
    let window_width = cx.update(|window, _| window.viewport_size().width);
    assert!(
        popover.left() > window_width / 2.,
        "the popover is anchored at the Disconnect button's end: {popover:?}"
    );
}
