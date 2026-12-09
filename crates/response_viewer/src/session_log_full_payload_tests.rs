//! Opening a spilled payload whole while its prefix is still being formatted: a read
//! that fails must leave the prefix shown, never "Formatting…" for good.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, TestAppContext};
use ui::test_support::{draw_window, init_test};

use crate::session_log::SessionLog;
use crate::session_store::SessionStore;

#[gpui::test]
fn test_a_failed_full_read_before_the_prefix_is_formatted_still_shows_the_prefix(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let len = 4096;
    let spilled = Payload::Spilled {
        // Never created: the full read fails.
        path: directory.path().join("missing-spill"),
        len,
        prefix: b"prefix text".to_vec(),
    };
    let event = SessionEvent::Received(Message {
        at: 1_700_000_000_000,
        kind: SessionMessageKind::Text,
        size: len,
        payload: spilled,
        fields: ProtocolFields::None,
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    runtime
        .block_on(store.push(event))
        .expect("the push must succeed");
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|_, cx| {
        let store = cx.new(|_| store);
        SessionLog::new(store, cx)
    });
    draw_window(cx);

    log.update(cx, |log, cx| {
        log.toggle(0, cx);
        log.open_full_payload(0, cx);
    });
    cx.run_until_parked();

    let lines = cx
        .read(|cx| log.read(cx).detail_text(0))
        .expect("the event stays expanded");
    assert!(
        !lines.iter().any(|line| line == "Formatting…"),
        "the prefix is formatted again after the failed read; got {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("prefix text")),
        "the prefix is shown; got {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("Could not read the full payload")),
        "the failed read says so; got {lines:?}"
    );
}
