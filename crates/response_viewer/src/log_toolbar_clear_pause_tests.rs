//! A confirmed Clear ends a Pause: the emptied log follows the next messages again.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Focusable as _, TestAppContext};
use pustman_actions::message_log::{Clear, ConfirmClear, Pause};
use ui::test_support::{draw_window, init_test};

use crate::session_log::SessionLog;
use crate::session_store::SessionStore;

#[gpui::test]
fn test_a_confirmed_clear_resumes_a_paused_log(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    runtime
        .block_on(store.push(SessionEvent::Received(Message {
            at: 1_700_000_000_000,
            kind: SessionMessageKind::Text,
            size: 5,
            payload: Payload::Inline(b"hello".to_vec()),
            fields: ProtocolFields::None,
        })))
        .expect("the push must succeed");
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(|_| store);
        SessionLog::new_in(store, window, cx)
    });
    let handle = cx.read(|cx| log.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    draw_window(cx);

    cx.dispatch_action(Pause);
    cx.run_until_parked();
    assert!(cx.read(|cx| log.read(cx).is_paused()));
    cx.dispatch_action(Clear);
    cx.run_until_parked();
    draw_window(cx);
    cx.dispatch_action(ConfirmClear);
    cx.run_until_parked();

    assert!(
        !cx.read(|cx| log.read(cx).is_paused()),
        "the cleared log is no longer paused"
    );
}
