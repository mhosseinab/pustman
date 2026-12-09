//! A cleared log forgets its expansions and its selection, so none sticks to the new
//! events that take the old numbers; and the time toggle switches every row between the
//! time of day and the time since the first message.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use pustman_actions::message_log::{Clear, ConfirmClear};
use ui::test_support::{draw_window, init_test, press_key};

use crate::session_log::{SessionLog, TimeMode};
use crate::session_store::SessionStore;

const FIRST_AT: u64 = 1_700_000_000_000;

fn received(at: u64, text: &str) -> SessionEvent {
    SessionEvent::Received(Message {
        at,
        kind: SessionMessageKind::Text,
        size: text.len() as u64,
        payload: Payload::Inline(text.as_bytes().to_vec()),
        fields: ProtocolFields::None,
    })
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build")
}

fn open_log<'a>(
    events: Vec<SessionEvent>,
    runtime: &tokio::runtime::Runtime,
    cx: &'a mut TestAppContext,
) -> (Entity<SessionLog>, &'a mut VisualTestContext) {
    let mut store = SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for event in events {
            store.push(event).await.expect("the push must succeed");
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
    (log, cx)
}

fn click_row(log: &Entity<SessionLog>, seq: usize, cx: &mut VisualTestContext) {
    let id = cx.read(|cx| log.read(cx).row_element_id(seq));
    let selector: &'static str = id.to_string().leak();
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("row {seq} must be on screen to be clicked"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn times(log: &Entity<SessionLog>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        (0..3)
            .map(|seq| {
                log.read(cx)
                    .summary(seq, cx)
                    .map(|row| row.time.to_string())
                    .unwrap_or_default()
            })
            .collect()
    })
}

#[gpui::test]
fn test_clear_forgets_expansions_and_selection_so_new_events_start_collapsed(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let (log, cx) = open_log(
        vec![received(FIRST_AT, "one"), received(FIRST_AT + 1, "two")],
        &runtime,
        cx,
    );
    click_row(&log, 0, cx);
    assert!(cx.read(|cx| log.read(cx).is_expanded(0)));
    assert_eq!(cx.read(|cx| log.read(cx).selected), Some(0));

    cx.dispatch_action(Clear);
    cx.dispatch_action(ConfirmClear);
    cx.run_until_parked();
    draw_window(cx);
    assert!(cx.read(|cx| log.read(cx).store().read(cx).is_empty()));
    assert!(!cx.read(|cx| log.read(cx).is_expanded(0)));
    assert_eq!(cx.read(|cx| log.read(cx).selected), None);

    // The next session's events take the cleared numbers.
    let store = cx.read(|cx| log.read(cx).store().clone());
    store.update(cx, |store, cx| {
        for (index, text) in ["three", "four"].into_iter().enumerate() {
            runtime
                .block_on(store.push(received(FIRST_AT + 10 + index as u64, text)))
                .expect("the push must succeed");
        }
        cx.notify();
    });
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| log.read(cx).summary(0, cx).map(|row| row.preview)),
        Some("three".into())
    );
    assert!(
        !cx.read(|cx| log.read(cx).is_expanded(0)),
        "the old expansion does not stick to the new event 0"
    );
    assert_eq!(cx.read(|cx| log.read(cx).detail_text(0)), None);
    assert_eq!(
        cx.read(|cx| log.read(cx).selected),
        None,
        "the old selection does not stick to the new event 0"
    );
}

#[gpui::test]
fn test_the_time_toggle_switches_rows_to_time_since_the_first_message_and_back(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let (log, cx) = open_log(
        vec![
            received(FIRST_AT, "one"),
            received(FIRST_AT + 1_500, "two"),
            received(FIRST_AT + 65_000, "three"),
        ],
        &runtime,
        cx,
    );
    assert_eq!(
        times(&log, cx),
        vec!["22:13:20.000", "22:13:21.500", "22:14:25.000"],
        "rows start on the UTC time of day"
    );

    // The time toggle is the first control after the list in tab order.
    let handle = cx.read(|cx| log.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus_next(cx));
    assert!(!cx.update(|window, _| handle.is_focused(window)));
    press_key(cx, "enter");
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(cx.read(|cx| log.read(cx).time_mode()), TimeMode::Relative);
    assert_eq!(
        times(&log, cx),
        vec!["+0 ms", "+1.5 s", "+1 m 05 s"],
        "rows read the time since the first message"
    );

    press_key(cx, "enter");
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(cx.read(|cx| log.read(cx).time_mode()), TimeMode::Absolute);
    assert_eq!(
        times(&log, cx),
        vec!["22:13:20.000", "22:13:21.500", "22:14:25.000"],
        "a second press goes back to the time of day"
    );
}
