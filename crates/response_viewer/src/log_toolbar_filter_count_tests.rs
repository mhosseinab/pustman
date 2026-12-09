//! While the type filter hides rows, a count badge sits beside the Filter button.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, TestAppContext};
use ui::test_support::{draw_window, init_test};

use super::FILTER_COUNT_SELECTOR;
use crate::session_log::SessionLog;
use crate::session_store::SessionStore;

#[gpui::test]
fn test_hiding_a_type_shows_the_filter_count_badge(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    for (index, kind) in [SessionMessageKind::Text, SessionMessageKind::Binary]
        .into_iter()
        .enumerate()
    {
        let payload = format!("message {index}").into_bytes();
        runtime
            .block_on(store.push(SessionEvent::Received(Message {
                at: 1_700_000_000_000,
                kind,
                size: payload.len() as u64,
                payload: Payload::Inline(payload),
                fields: ProtocolFields::None,
            })))
            .expect("the push must succeed");
    }
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(|_| store);
        let mut log = SessionLog::new_in(store, window, cx);
        log.use_compact_toolbar(cx);
        log
    });
    draw_window(cx);
    assert!(cx.debug_bounds(FILTER_COUNT_SELECTOR).is_none());

    log.update(cx, |log, cx| {
        log.toggle_hidden_kind(SessionMessageKind::Binary, cx)
    });
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(FILTER_COUNT_SELECTOR).is_some(),
        "the badge counts the hidden row"
    );
}
