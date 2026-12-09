//! The WebSocket log toolbar's Copy takes the rows the filters show, not one payload.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, TestAppContext};
use pustman_actions::message_log::FilterSent;
use ui::test_support::{draw_window, init_test};

use crate::session_log::SessionLog;
use crate::session_store::SessionStore;

fn message(text: &str) -> Message {
    Message {
        at: 1_700_000_000_000,
        kind: SessionMessageKind::Text,
        size: text.len() as u64,
        payload: Payload::Inline(text.as_bytes().to_vec()),
        fields: ProtocolFields::None,
    }
}

#[gpui::test]
fn test_copy_takes_every_visible_row_and_no_hidden_one(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    for event in [
        SessionEvent::Sent(message("first-out")),
        SessionEvent::Received(message("came-back")),
        SessionEvent::Sent(message("second-out")),
    ] {
        runtime
            .block_on(store.push(event))
            .expect("the push must succeed");
    }
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(|_| store);
        SessionLog::new_in(store, window, cx)
    });
    let handle = cx.read(|cx| gpui::Focusable::focus_handle(log.read(cx), cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    draw_window(cx);
    cx.dispatch_action(FilterSent);
    cx.run_until_parked();

    cx.update(|window, cx| log.update(cx, |log, cx| log.copy_visible_rows(window, cx)));

    let copied = cx
        .update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("the rows were copied");
    let lines: Vec<&str> = copied.lines().collect();
    assert_eq!(lines.len(), 2, "{copied}");
    assert!(
        lines[0].contains("first-out") && lines[0].contains("Sent"),
        "{copied}"
    );
    assert!(lines[1].contains("second-out"), "{copied}");
    assert!(!copied.contains("came-back"), "a hidden row is not copied");
}
