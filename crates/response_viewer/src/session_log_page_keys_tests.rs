//! PageDown and PageUp move the Message log's selection a screenful at a time.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Focusable as _, TestAppContext};
use ui::test_support::{draw_window, init_test, press_key};

use crate::session_log::SessionLog;
use crate::session_store::SessionStore;

#[gpui::test]
fn test_page_down_and_page_up_move_the_selection_a_screenful(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for index in 0..500u64 {
            let payload = format!("message {index}").into_bytes();
            store
                .push(SessionEvent::Received(Message {
                    at: 1_700_000_000_000 + index,
                    kind: SessionMessageKind::Text,
                    size: payload.len() as u64,
                    payload: Payload::Inline(payload),
                    fields: ProtocolFields::None,
                }))
                .await
                .expect("the push must succeed");
        }
    });
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|_, cx| {
        let store = cx.new(|_| store);
        SessionLog::new(store, cx)
    });
    let handle = cx.read(|cx| log.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    draw_window(cx);

    press_key(cx, "home");
    draw_window(cx);
    assert_eq!(cx.read(|cx| log.read(cx).selected), Some(0));

    press_key(cx, "pagedown");
    draw_window(cx);
    let paged = cx
        .read(|cx| log.read(cx).selected)
        .expect("a row stays selected");
    assert!(
        paged > 1 && paged < 499,
        "PageDown moves more than one row and less than all of them; got {paged}"
    );

    press_key(cx, "pageup");
    draw_window(cx);
    assert_eq!(
        cx.read(|cx| log.read(cx).selected),
        Some(0),
        "PageUp moves back the same screenful"
    );
}
