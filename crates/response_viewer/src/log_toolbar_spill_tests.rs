//! Copy and Export reach a spilled payload whole: Copy reads the file off the
//! foreground before it fills the clipboard, and Export streams it into the event's line.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use pustman_actions::message_log::{CopyPayload, Export};
use ui::test_support::{draw_window, init_test};

use crate::session_log::SessionLog;
use crate::session_store::{PREVIEW_LEN, SPILL_THRESHOLD, SessionStore};

/// What the spilled payload ends with: only its file holds these bytes.
const TAIL_MARKER: &str = "the-tail-only-the-spill-file-holds";

/// Text over [`SPILL_THRESHOLD`], so the store spills it, ending in [`TAIL_MARKER`].
fn spilled_text() -> String {
    let mut text: String = "abcdefghij"
        .chars()
        .cycle()
        .take(SPILL_THRESHOLD + 10)
        .collect();
    text.push_str(TAIL_MARKER);
    text
}

fn open_log<'a>(
    payload: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<SessionLog>, &'a mut VisualTestContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    runtime
        .block_on(store.push(SessionEvent::Received(Message {
            at: 1_700_000_000_000,
            kind: SessionMessageKind::Text,
            size: payload.len() as u64,
            payload: Payload::Inline(payload.as_bytes().to_vec()),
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

fn held_prefix_len(log: &Entity<SessionLog>, cx: &VisualTestContext) -> Option<usize> {
    cx.read(|cx| match log.read(cx).store().read(cx).event(0) {
        Some(SessionEvent::Received(Message {
            payload: Payload::Spilled { prefix, .. },
            ..
        })) => Some(prefix.len()),
        _ => None,
    })
}

#[gpui::test]
fn test_copy_of_a_spilled_payload_puts_the_whole_payload_on_the_clipboard(cx: &mut TestAppContext) {
    let payload = spilled_text();
    let (log, cx) = open_log(&payload, cx);
    assert_eq!(
        held_prefix_len(&log, cx),
        Some(PREVIEW_LEN),
        "the payload is spilled: only its preview is in memory"
    );
    log.update(cx, |log, _| log.selected = Some(0));

    cx.dispatch_action(CopyPayload);
    cx.run_until_parked();

    let copied = cx
        .update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("the spilled payload reaches the clipboard");
    assert_eq!(copied.len(), payload.len(), "the copy is the whole payload");
    assert!(
        copied == payload,
        "the clipboard holds the preview and the file's bytes, in order"
    );
    assert!(copied.ends_with(TAIL_MARKER));
}

#[gpui::test]
fn test_export_of_a_spilled_payload_writes_the_whole_payload_into_its_line(
    cx: &mut TestAppContext,
) {
    let payload = spilled_text();
    let (log, cx) = open_log(&payload, cx);
    assert_eq!(held_prefix_len(&log, cx), Some(PREVIEW_LEN));
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let target = directory.path().join("session.jsonl");

    cx.dispatch_action(Export);
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();

    let written = std::fs::read(&target).expect("the export must write the file");
    let lines: Vec<&[u8]> = written
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(lines.len(), 1, "one line for the one event");
    let line: serde_json::Value =
        serde_json::from_slice(lines[0]).expect("the line is one JSON document");
    let exported_payload = &line["message"]["payload"];
    assert_eq!(exported_payload["encoding"], "utf8");
    let exported = exported_payload["data"]
        .as_str()
        .expect("a text payload is exported as a string");
    assert_eq!(exported.len(), payload.len());
    assert!(exported == payload, "the line carries the payload whole");
    assert!(
        exported_payload.get("spilled").is_none(),
        "nothing marks the exported payload as partial"
    );
}
