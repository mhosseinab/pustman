//! Copy takes only a payload that is on screen, and says when it copied base64.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use pustman_actions::message_log::{CopyPayload, FilterSent};
use ui::test_support::{draw_window, init_test};

use super::clipboard_text;
use crate::session_log::SessionLog;
use crate::session_store::SessionStore;

fn open_log(cx: &mut TestAppContext) -> (Entity<SessionLog>, &mut VisualTestContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    runtime
        .block_on(store.push(SessionEvent::Received(Message {
            at: 1_700_000_000_000,
            kind: SessionMessageKind::Text,
            size: 13,
            payload: Payload::Inline(b"hidden-by-now".to_vec()),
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
    (log, cx)
}

#[gpui::test]
fn test_copy_does_not_take_a_selected_message_the_filter_hides(cx: &mut TestAppContext) {
    let (log, cx) = open_log(cx);
    log.update(cx, |log, _| log.selected = Some(0));
    // Only sent messages: the selected received one leaves the list.
    cx.dispatch_action(FilterSent);
    cx.run_until_parked();
    draw_window(cx);

    cx.dispatch_action(CopyPayload);
    cx.run_until_parked();

    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied, None, "nothing hidden reaches the clipboard");
}

#[test]
fn test_a_binary_payload_is_copied_as_base64_and_says_so() {
    let copied = clipboard_text(SessionMessageKind::Binary, &[0xff, 0x00]);
    assert!(copied.base64);
    assert_eq!(copied.text, "/wA=");
    let text = clipboard_text(SessionMessageKind::Text, b"plain");
    assert!(!text.base64);
    assert_eq!(text.text, "plain");
}
