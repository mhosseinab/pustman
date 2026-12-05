//! The store-wide memory cap: past its byte or event budget the store drops its
//! oldest events, counts them, hands their spill files back for deletion off the
//! foreground, and keeps sequence numbers and the filter index stable.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, TestAppContext};
use ui::components::banner::banner_message_selector;
use ui::test_support::{draw_window, init_test};

use super::*;
use crate::session_log::{SessionLog, dropped_notice};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build")
}

fn message(payload: Vec<u8>, fields: ProtocolFields) -> Message {
    Message {
        at: 1_700_000_000_000,
        kind: SessionMessageKind::Text,
        size: payload.len() as u64,
        payload: Payload::Inline(payload),
        fields,
    }
}

/// A received text message whose payload names its push order: `message-0007` and a pad
/// up to `len` bytes.
fn numbered(index: usize, len: usize) -> SessionEvent {
    let mut payload = format!("message-{index:04}").into_bytes();
    payload.resize(len.max(payload.len()), b'.');
    SessionEvent::Received(message(payload, ProtocolFields::None))
}

fn payload_text(event: &SessionEvent) -> String {
    match event {
        SessionEvent::Sent(message) | SessionEvent::Received(message) => {
            String::from_utf8_lossy(message.payload.bytes()).into_owned()
        }
        _ => panic!("the event must be a message"),
    }
}

fn spilled_path(event: &SessionEvent) -> std::path::PathBuf {
    match event {
        SessionEvent::Sent(message) | SessionEvent::Received(message) => match &message.payload {
            Payload::Spilled { path, .. } => path.clone(),
            Payload::Inline(_) => panic!("the payload must have been spilled"),
        },
        _ => panic!("the event must be a message"),
    }
}

fn budget(max_bytes: usize, max_events: usize) -> SessionBudget {
    SessionBudget {
        max_bytes,
        max_events,
    }
}

fn push_all(store: &mut SessionStore, events: impl IntoIterator<Item = SessionEvent>) {
    let runtime = runtime();
    runtime.block_on(async {
        for event in events {
            store.push(event).await.expect("the push must succeed");
        }
    });
}

#[test]
fn test_default_budget_is_64_mib_and_100_000_events() {
    assert_eq!(SessionBudget::default(), budget(64 * 1024 * 1024, 100_000));
}

#[test]
fn test_store_past_the_byte_budget_drops_the_oldest_events_and_counts_them() {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1_000, 1_000));
    push_all(&mut store, (0..15).map(|index| numbered(index, 100)));

    assert_eq!(store.len(), 10, "1,000 bytes hold ten 100-byte messages");
    assert_eq!(store.dropped(), 5);
    assert!(store.held_bytes() <= 1_000);
    assert!(payload_text(&store.events()[0]).starts_with("message-0005"));
    assert!(store.event(4).is_none(), "a dropped event is gone");
    let newest = store.event(14).expect("the newest event is held");
    assert!(payload_text(newest).starts_with("message-0014"));
}

#[test]
fn test_store_past_the_event_budget_drops_the_oldest_events() {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 3));
    push_all(&mut store, (0..7).map(|index| numbered(index, 20)));

    assert_eq!(store.len(), 3);
    assert_eq!(store.dropped(), 4);
    assert!(payload_text(&store.events()[0]).starts_with("message-0004"));
}

#[test]
fn test_protocol_field_bytes_count_toward_the_budget() {
    let sse = |index: usize| {
        SessionEvent::Received(message(
            Vec::new(),
            ProtocolFields::Sse {
                event: Some("update".to_owned()),
                id: Some(format!("{index:0>200}")),
                retry: None,
            },
        ))
    };
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1_000, 1_000));
    push_all(&mut store, (0..1).map(sse));
    assert_eq!(
        store.held_bytes(),
        "update".len() + 200,
        "an empty payload's SSE event name and id are held in memory"
    );

    push_all(&mut store, (1..10).map(sse));
    assert!(store.held_bytes() <= 1_000);
    assert_eq!(store.len(), 4, "206 bytes each: four fit in 1,000");
    assert_eq!(store.dropped(), 6);
}

#[test]
fn test_lifecycle_event_text_counts_toward_the_budget() {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 1_000));
    push_all(
        &mut store,
        [
            SessionEvent::Connecting {
                target: "https://api.example.test/stream".to_owned(),
            },
            SessionEvent::Error(api_model::SessionError {
                message: "boom".to_owned(),
            }),
        ],
    );
    assert_eq!(
        store.held_bytes(),
        "https://api.example.test/stream".len() + "boom".len()
    );
}

#[test]
fn test_dropped_spill_files_are_handed_back_and_deleted_when_dropped() {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 30, 1));
    let big = |index: usize| numbered(index, SPILL_THRESHOLD + 10);
    push_all(&mut store, [big(0)]);
    let first = spilled_path(&store.events()[0]);

    push_all(&mut store, [big(1)]);
    let second = spilled_path(&store.events()[0]);
    assert_eq!(store.dropped(), 1);
    assert!(
        first.exists(),
        "the store never deletes a file itself: deleting is IO for a background task"
    );

    let dropped = store.take_dropped_spill_files();
    assert!(store.take_dropped_spill_files().is_empty(), "taken once");
    drop(dropped);
    assert!(!first.exists(), "the dropped event's spill file is deleted");
    assert!(second.exists(), "the held event's spill file stays");
}

#[test]
fn test_filter_index_stays_correct_after_drops() {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 10));
    store
        .set_filter(SessionFilter {
            text: "keep".to_owned(),
            ..SessionFilter::default()
        })
        .expect("the filter must compile");
    let event = |index: usize| {
        let text = if index.is_multiple_of(3) {
            "keep"
        } else {
            "skip"
        };
        SessionEvent::Received(message(
            format!("{text}-{index}").into_bytes(),
            ProtocolFields::None,
        ))
    };
    push_all(&mut store, (0..100).map(event));

    let expected: Vec<usize> = (90..100)
        .filter(|index: &usize| index.is_multiple_of(3))
        .collect();
    assert_eq!(store.filtered(), expected.as_slice());
    for &seq in store.filtered() {
        let held = store.event(seq).expect("every filtered row is held");
        assert!(payload_text(held).starts_with("keep"));
    }

    store
        .set_filter(SessionFilter {
            text: "keep".to_owned(),
            ..SessionFilter::default()
        })
        .expect("the filter must compile");
    assert_eq!(
        store.filtered(),
        expected.as_slice(),
        "a recomputed filter names the same sequence numbers"
    );
}

#[test]
fn test_sequence_numbers_stay_unique_after_drops() {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 7));
    push_all(&mut store, (0..1_000).map(|index| numbered(index, 16)));

    assert_eq!(store.dropped(), 993);
    assert_eq!(store.end_seq(), 1_000);
    for seq in store.dropped()..store.end_seq() {
        let event = store
            .event(seq)
            .expect("every held sequence number has its event");
        assert!(payload_text(event).starts_with(&format!("message-{seq:04}")));
    }
    assert!(store.event(store.end_seq()).is_none());
}

#[test]
fn test_clear_restarts_the_numbering_and_the_dropped_count() {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 2));
    push_all(&mut store, (0..5).map(|index| numbered(index, 16)));
    let generation = store.generation();

    drop(store.clear());
    assert_eq!(store.dropped(), 0);
    assert_eq!(store.held_bytes(), 0);
    assert_ne!(
        store.generation(),
        generation,
        "a clear is told apart from a drop"
    );
    push_all(&mut store, [numbered(9, 16)]);
    assert!(payload_text(store.event(0).expect("seq 0 again")).starts_with("message-0009"));
}

#[test]
fn test_snapshot_exports_what_is_held_and_knows_how_many_were_dropped() {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 2));
    push_all(&mut store, (0..5).map(|index| numbered(index, 16)));

    let snapshot = store.snapshot();
    assert_eq!(snapshot.dropped(), 3);
    let mut exported = Vec::new();
    snapshot
        .export_jsonl(&mut exported)
        .expect("the export must succeed");
    let text = String::from_utf8(exported).expect("JSON lines are UTF-8");
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("message-0003") && text.contains("message-0004"));
    assert!(!text.contains("message-0002"));
}

#[test]
fn test_dropped_notice_names_how_many_older_messages_were_dropped() {
    assert_eq!(dropped_notice(0), None);
    assert_eq!(
        dropped_notice(1).as_deref(),
        Some("1 older message was dropped to keep the log's memory bounded.")
    );
    assert_eq!(
        dropped_notice(1_234).as_deref(),
        Some("1234 older messages were dropped to keep the log's memory bounded.")
    );
}

#[gpui::test]
fn test_log_shows_the_dropped_notice_and_only_held_rows(cx: &mut TestAppContext) {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 3));
    push_all(&mut store, (0..5).map(|index| numbered(index, 16)));
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|_, cx| {
        let store = cx.new(|_| store);
        SessionLog::new(store, cx)
    });
    draw_window(cx);

    let notice = dropped_notice(2).expect("two were dropped");
    let selector: &'static str = Box::leak(banner_message_selector(&notice).into_boxed_str());
    assert!(
        cx.debug_bounds(selector).is_some(),
        "the log shows the notice"
    );
    for seq in 0..5 {
        let id = cx.read(|cx| log.read(cx).row_element_id(seq));
        let row: &'static str = Box::leak(id.to_string().into_boxed_str());
        assert_eq!(
            cx.debug_bounds(row).is_some(),
            seq >= 2,
            "row {seq} is drawn only while it is held"
        );
    }
}

#[gpui::test]
fn test_log_forgets_expansion_and_selection_of_dropped_events(cx: &mut TestAppContext) {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 3));
    push_all(&mut store, (0..3).map(|index| numbered(index, 16)));
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|_, cx| {
        let store = cx.new(|_| store);
        SessionLog::new(store, cx)
    });
    let store = cx.read(|cx| log.read(cx).store().clone());
    log.update(cx, |log, cx| {
        log.selected = Some(0);
        log.toggle(0, cx);
        log.toggle(2, cx);
    });
    cx.run_until_parked();

    let prepared = runtime().block_on(async {
        SessionStore::prepare(numbered(3, 16), &SecretValues::new())
            .await
            .expect("the event must prepare")
    });
    store.update(cx, |store, cx| {
        store.push_prepared(prepared);
        cx.notify();
    });
    cx.run_until_parked();
    draw_window(cx);

    cx.read(|cx| {
        let log = log.read(cx);
        assert!(
            !log.is_expanded(0),
            "the dropped event's expansion is forgotten"
        );
        assert!(log.is_expanded(2), "a held event stays expanded");
        assert_eq!(log.selected, None, "a dropped event is no longer selected");
    });
}

#[gpui::test]
fn test_log_deletes_dropped_spill_files_off_the_foreground(cx: &mut TestAppContext) {
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 30, 1));
    push_all(&mut store, [numbered(0, SPILL_THRESHOLD + 10)]);
    let first = spilled_path(&store.events()[0]);
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|_, cx| {
        let store = cx.new(|_| store);
        SessionLog::new(store, cx)
    });
    let store = cx.read(|cx| log.read(cx).store().clone());

    let prepared = runtime().block_on(async {
        SessionStore::prepare(numbered(1, SPILL_THRESHOLD + 10), &SecretValues::new())
            .await
            .expect("the event must prepare")
    });
    store.update(cx, |store, cx| {
        store.push_prepared(prepared);
        cx.notify();
    });
    cx.run_until_parked();

    assert!(!first.exists(), "the dropped event's spill file is deleted");
    let second = cx.read(|cx| spilled_path(&store.read(cx).events()[0]));
    assert!(second.exists(), "the held event's spill file stays");
}

#[test]
fn test_export_note_says_older_messages_were_dropped() {
    use crate::log_toolbar::export_dropped_note;
    assert_eq!(export_dropped_note(0), None);
    let note = export_dropped_note(42).expect("42 were dropped");
    assert!(note.contains("42 older messages were dropped"), "{note}");
}

#[test]
fn test_held_bytes_stay_the_sum_of_the_held_events_through_drops_compactions_and_clear() {
    let sum = |store: &SessionStore| store.events().iter().map(held_bytes_of).sum::<usize>();
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(4_000, 7));
    let event = |index: usize| match index % 3 {
        0 => numbered(index, 16 + index % 50),
        1 => SessionEvent::Received(message(
            Vec::new(),
            ProtocolFields::Sse {
                event: Some("update".to_owned()),
                id: Some(format!("id-{index}")),
                retry: None,
            },
        )),
        _ => SessionEvent::Error(api_model::SessionError {
            message: format!("error {index}"),
        }),
    };
    push_all(&mut store, (0..1_000).map(event));
    assert_eq!(store.dropped(), 993, "the run drops and compacts");
    assert_eq!(store.held_bytes(), sum(&store));

    drop(store.clear());
    assert_eq!(store.held_bytes(), sum(&store));
    push_all(&mut store, (0..20).map(event));
    assert_eq!(store.held_bytes(), sum(&store));
}

/// The rows drawn on screen, by sequence number, with where each is drawn.
fn drawn_rows(
    log: &gpui::Entity<SessionLog>,
    seqs: std::ops::Range<usize>,
    cx: &mut gpui::VisualTestContext,
) -> Vec<(usize, gpui::Bounds<gpui::Pixels>)> {
    seqs.filter_map(|seq| {
        let id = cx.read(|cx| log.read(cx).row_element_id(seq));
        let selector: &'static str = Box::leak(id.to_string().into_boxed_str());
        cx.debug_bounds(selector).map(|bounds| (seq, bounds))
    })
    .collect()
}

#[gpui::test]
fn test_paused_log_keeps_the_top_row_in_place_when_older_events_are_dropped(
    cx: &mut TestAppContext,
) {
    use gpui::Focusable as _;
    use pustman_actions::message_log::Pause;

    let runtime = runtime();
    let mut store = SessionStore::with_budget(SecretValues::new(), budget(1 << 20, 200));
    let multi_line = b"line one\nline two\nline three\nline four".to_vec();
    push_all(
        &mut store,
        (0..200).map(|index| {
            if index == 1 {
                SessionEvent::Received(message(multi_line.clone(), ProtocolFields::None))
            } else {
                numbered(index, 16)
            }
        }),
    );
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(|_| store);
        SessionLog::new_in(store, window, cx)
    });
    let store = cx.read(|cx| log.read(cx).store().clone());
    let handle = cx.read(|cx| log.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    // An expanded row among the ones about to be dropped: its detail lines go too.
    log.update(cx, |log, cx| log.toggle(1, cx));
    cx.run_until_parked();
    log.update(cx, |log, cx| {
        log.scroll_to_end(cx);
        cx.notify();
    });
    draw_window(cx);
    cx.dispatch_action(Pause);
    cx.run_until_parked();
    draw_window(cx);

    let before = drawn_rows(&log, 0..210, cx);
    let (top_seq, top_bounds) = *before.first().expect("rows are drawn");
    assert!(top_seq > 5, "the list is scrolled down to the newest rows");

    let push = |range: std::ops::Range<usize>, cx: &mut gpui::VisualTestContext| {
        store.update(cx, |store, cx| {
            for index in range {
                runtime
                    .block_on(store.push(numbered(index, 16)))
                    .expect("the push must succeed");
            }
            cx.notify();
        });
        cx.run_until_parked();
        draw_window(cx);
    };

    // The first drop also shows the notice above the list, which moves the whole list
    // down once; the top row stays the same event.
    push(200..205, cx);
    assert_eq!(cx.read(|cx| store.read(cx).dropped()), 5);
    let after_first = drawn_rows(&log, 0..215, cx);
    let (seq, bounds) = *after_first.first().expect("rows are drawn");
    assert_eq!(seq, top_seq, "the top row stays the same event");
    assert_eq!(bounds.size, top_bounds.size);

    // With the notice shown, a drop moves nothing on screen.
    push(205..210, cx);
    assert_eq!(cx.read(|cx| store.read(cx).dropped()), 10);
    let after_second = drawn_rows(&log, 0..215, cx);
    assert_eq!(
        after_second.first().copied(),
        Some((seq, bounds)),
        "the top row stays the same event in the same place"
    );
}
