//! "Open full payload" after a failed read: the line says what went wrong and offers
//! "Try again", and a click on it reads the payload again and shows it whole.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use ui::components::button::BUTTON_CONTENT_SELECTOR;
use ui::test_support::{draw_window, init_test};

use crate::session_log::SessionLog;
use crate::session_store::SessionStore;

const PREFIX: &str = "prefix text ";
const TAIL: &str = "and the tail from disk";

fn open_log(
    payload: Payload,
    cx: &mut TestAppContext,
) -> (Entity<SessionLog>, &mut VisualTestContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    runtime
        .block_on(store.push(SessionEvent::Received(Message {
            at: 1_700_000_000_000,
            kind: SessionMessageKind::Text,
            size: payload.bytes().len() as u64,
            payload,
            fields: ProtocolFields::None,
        })))
        .expect("the push must succeed");
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|_, cx| {
        let store = cx.new(|_| store);
        SessionLog::new(store, cx)
    });
    draw_window(cx);
    (log, cx)
}

fn detail_text(log: &Entity<SessionLog>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| log.read(cx).detail_text(0))
        .expect("the event stays expanded")
}

/// Click the button on the expanded event's last line: "Open full payload", or
/// "Try again" after a failed read. It is the last button the frame paints, so the
/// shared button-content selector holds its bounds; the test checks they lie on the line.
fn click_open_full(log: &Entity<SessionLog>, cx: &mut VisualTestContext) {
    let last = detail_text(log, cx).len() - 1;
    let id = cx.read(|cx| log.read(cx).detail_line_element_id(0, last));
    let selector: &'static str = id.to_string().leak();
    let line = cx
        .debug_bounds(selector)
        .expect("the open-full line is on screen");
    let button = cx
        .debug_bounds(BUTTON_CONTENT_SELECTOR)
        .expect("a button is on screen");
    assert!(
        line.contains(&button.center()),
        "the last button painted is the one on the open-full line"
    );
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_try_again_after_a_failed_full_read_reads_the_payload_and_shows_it_whole(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    // Not there yet: the first read fails.
    let path = directory.path().join("spill");
    let len = u64::try_from(PREFIX.len() + TAIL.len()).expect("a short payload");
    let (log, cx) = open_log(
        Payload::Spilled {
            path: path.clone(),
            len,
            prefix: PREFIX.as_bytes().to_vec(),
        },
        cx,
    );
    log.update(cx, |log, cx| log.toggle(0, cx));
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        detail_text(&log, cx).last().map(String::as_str),
        Some("Open full payload")
    );

    click_open_full(&log, cx);
    let failed = detail_text(&log, cx);
    let error = failed.last().expect("the open-full line stays");
    assert!(
        error.starts_with("Could not read the full payload"),
        "the failed read says so on the line that offers to try again; got {failed:?}"
    );
    assert!(
        !failed.iter().any(|line| line.contains(TAIL)),
        "nothing was read"
    );

    std::fs::write(&path, TAIL).expect("the spill file is written");
    click_open_full(&log, cx);

    let lines = detail_text(&log, cx);
    assert!(
        lines.iter().any(|line| line == &format!("{PREFIX}{TAIL}")),
        "the retry shows the payload whole; got {lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.starts_with("Could not read") || line == "Open full payload"),
        "the error and the button are gone once the payload is open; got {lines:?}"
    );
}
