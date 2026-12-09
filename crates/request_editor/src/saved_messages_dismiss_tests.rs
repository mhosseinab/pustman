//! Closing the Saved messages popover drops a rename in progress and its error.

use std::collections::BTreeMap;

use api_model::{Auth, ItemId, WebSocketRequest};
use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};

use crate::saved_messages::saved_message;
use crate::websocket_editor::{ComposerKind, WebSocketEditor};

#[gpui::test]
fn test_a_rename_error_is_gone_when_the_popover_reopens(cx: &mut TestAppContext) {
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
        saved_messages: vec![
            saved_message("first", ComposerKind::Text, String::from("a")),
            saved_message("second", ComposerKind::Text, String::from("b")),
        ],
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request, window, cx));
    draw_window(cx);

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.toggle_saved(window, cx));
        let list = editor.read(cx).saved_messages().clone();
        list.update(cx, |list, cx| {
            list.start_rename(0, window, cx);
            let input = list.rename_input().clone();
            input.update(cx, |input, cx| input.set_text("second", cx));
            list.commit_rename(window, cx);
        });
        assert!(list.read(cx).error().is_some(), "the clash is reported");

        editor.update(cx, |editor, cx| editor.toggle_saved(window, cx));
        editor.update(cx, |editor, cx| editor.toggle_saved(window, cx));
        assert!(editor.read(cx).is_saved_open());
        assert_eq!(list.read(cx).error(), None);
    });
    draw_window(cx);
}
