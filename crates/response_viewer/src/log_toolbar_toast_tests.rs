//! Copy and Export tell the user how they went, as toasts over the workspace: a copy
//! that had to use base64 or could not read its payload, an export that left out dropped
//! messages or could not write its file (AGENTS.md: errors reach the user).

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use pustman_actions::message_log::{CopyPayload, Export};
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{COPIED_AS_BASE64, export_dropped_note, write_session};
use crate::session_log::{SessionLog, read_spilled};
use crate::session_store::{SessionBudget, SessionStore};

fn received(index: u64, kind: SessionMessageKind, payload: Payload) -> SessionEvent {
    SessionEvent::Received(Message {
        at: 1_700_000_000_000 + index,
        kind,
        size: payload.bytes().len() as u64,
        payload,
        fields: ProtocolFields::None,
    })
}

/// A workspace window, and a log over `store` in it: the log's toasts land on the
/// window's workspace, as they do in the app.
fn open_log(
    store: SessionStore,
    cx: &mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<SessionLog>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        init_test(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    let log = cx.update(|window, cx| {
        let store = cx.new(|_| store);
        cx.new(|cx| SessionLog::new_in(store, window, cx))
    });
    (workspace, log, cx)
}

fn store_with(events: Vec<SessionEvent>, budget: SessionBudget) -> SessionStore {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::with_budget(SecretValues::new(), budget);
    runtime.block_on(async {
        for event in events {
            store.push(event).await.expect("the push must succeed");
        }
    });
    store
}

fn toast_count(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| workspace.read_with(cx, |workspace, cx| workspace.toasts().read(cx).len()))
}

fn toast_shown(message: &str, cx: &mut VisualTestContext) -> bool {
    draw_window(cx);
    let selector: &'static str = toast_message_selector(message).leak();
    cx.debug_bounds(selector).is_some()
}

fn copy(log: &Entity<SessionLog>, cx: &mut VisualTestContext) {
    log.update_in(cx, |log, window, cx| {
        log.selected = Some(0);
        log.copy_payload(&CopyPayload, window, cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn test_copying_a_binary_payload_toasts_that_it_was_copied_as_base64(cx: &mut TestAppContext) {
    let store = store_with(
        vec![received(
            0,
            SessionMessageKind::Binary,
            Payload::Inline(vec![0xff, 0x00]),
        )],
        SessionBudget::default(),
    );
    let (workspace, log, cx) = open_log(store, cx);

    copy(&log, cx);

    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("/wA=".to_owned())
    );
    assert_eq!(toast_count(&workspace, cx), 1);
    assert!(
        toast_shown(COPIED_AS_BASE64, cx),
        "the toast says the clipboard holds base64"
    );
}

#[gpui::test]
fn test_a_spilled_payload_that_cannot_be_read_toasts_the_copy_failure(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    // Never created: the copy's read fails.
    let path = directory.path().join("missing-spill");
    let prefix = b"prefix text".to_vec();
    let len = 4096;
    let store = store_with(
        vec![received(
            0,
            SessionMessageKind::Text,
            Payload::Spilled {
                path: path.clone(),
                len,
                prefix: prefix.clone(),
            },
        )],
        SessionBudget::default(),
    );
    let (workspace, log, cx) = open_log(store, cx);
    let error = read_spilled(&path, &prefix, len).expect_err("the spill file is missing");

    copy(&log, cx);

    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        None,
        "nothing reaches the clipboard"
    );
    assert_eq!(toast_count(&workspace, cx), 1);
    assert!(
        toast_shown(&format!("Could not copy the payload — {error}"), cx),
        "the failed read is a toast"
    );
}

#[gpui::test]
fn test_copy_with_nothing_selected_toasts_what_to_do(cx: &mut TestAppContext) {
    let store = store_with(
        vec![received(
            0,
            SessionMessageKind::Text,
            Payload::Inline(b"hello".to_vec()),
        )],
        SessionBudget::default(),
    );
    let (workspace, log, cx) = open_log(store, cx);

    log.update_in(cx, |log, window, cx| {
        log.copy_payload(&CopyPayload, window, cx)
    });
    cx.run_until_parked();

    assert_eq!(toast_count(&workspace, cx), 1);
    assert!(toast_shown("Select a message to copy its payload.", cx));
}

#[gpui::test]
fn test_an_export_after_dropped_messages_toasts_what_the_file_lacks(cx: &mut TestAppContext) {
    let budget = SessionBudget {
        max_events: 2,
        ..SessionBudget::default()
    };
    let events = (0..3)
        .map(|index| {
            received(
                index,
                SessionMessageKind::Text,
                Payload::Inline(format!("message {index}").into_bytes()),
            )
        })
        .collect();
    let store = store_with(events, budget);
    assert_eq!(store.dropped(), 1, "the budget dropped the oldest message");
    let (workspace, log, cx) = open_log(store, cx);
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let target = directory.path().join("session.jsonl");

    log.update_in(cx, |log, window, cx| log.export(&Export, window, cx));
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();

    let written = std::fs::read_to_string(&target).expect("the export writes the file");
    assert_eq!(
        written.lines().count(),
        2,
        "the file holds what the log holds"
    );
    let note = export_dropped_note(1).expect("one dropped message has a note");
    assert_eq!(toast_count(&workspace, cx), 1);
    assert!(
        toast_shown(&note, cx),
        "the toast says a message was dropped"
    );
}

#[gpui::test]
fn test_an_export_that_cannot_write_its_file_toasts_the_failure(cx: &mut TestAppContext) {
    let store = store_with(
        vec![received(
            0,
            SessionMessageKind::Text,
            Payload::Inline(b"hello".to_vec()),
        )],
        SessionBudget::default(),
    );
    let snapshot_for_error = store.snapshot();
    let (workspace, log, cx) = open_log(store, cx);
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    // A directory stands where the file would go: the write cannot replace it.
    let target = directory.path().join("taken");
    std::fs::create_dir(&target).expect("the blocking directory is created");
    let error = write_session(&target, &snapshot_for_error)
        .expect_err("a directory cannot be replaced by the export");
    drop(snapshot_for_error);

    log.update_in(cx, |log, window, cx| log.export(&Export, window, cx));
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();

    assert!(target.is_dir(), "the directory is left as it was");
    assert_eq!(toast_count(&workspace, cx), 1);
    assert!(
        toast_shown(&format!("Could not export the session — {error:#}"), cx),
        "the failed write is a toast"
    );
}
