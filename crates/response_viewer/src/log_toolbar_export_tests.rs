//! Export writes through a temp file and runs one at a time: a second Export while one
//! is in flight is ignored, and a write that fails leaves the user's old file whole.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use pustman_actions::message_log::Export;
use ui::test_support::{draw_window, init_test};

use crate::save_body::write_atomic;
use crate::session_log::SessionLog;

fn open_log(cx: &mut TestAppContext) -> (Entity<SessionLog>, &mut VisualTestContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = crate::session_store::SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for index in 0..3u64 {
            let payload = format!("message {index}").into_bytes();
            let message = Message {
                at: 1_700_000_000_000 + index,
                kind: SessionMessageKind::Text,
                size: payload.len() as u64,
                payload: Payload::Inline(payload),
                fields: ProtocolFields::None,
            };
            store
                .push(SessionEvent::Received(message))
                .await
                .expect("the push must succeed");
        }
    });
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
fn test_a_second_export_while_one_runs_opens_no_second_save_dialog(cx: &mut TestAppContext) {
    let (_log, cx) = open_log(cx);
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let target = directory.path().join("session.jsonl");

    cx.dispatch_action(Export);
    cx.dispatch_action(Export);
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    assert!(
        !cx.did_prompt_for_new_path(),
        "the second Export must not queue a second save dialog"
    );
    cx.run_until_parked();

    let written = std::fs::read_to_string(&target).expect("the first export writes the file");
    assert_eq!(written.lines().count(), 3, "one line per event");
}

#[gpui::test]
fn test_export_can_run_again_once_the_first_has_finished(cx: &mut TestAppContext) {
    let (_log, cx) = open_log(cx);
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let first = directory.path().join("first.jsonl");
    let second = directory.path().join("second.jsonl");

    cx.dispatch_action(Export);
    cx.simulate_new_path_selection(|_| Some(first.clone()));
    cx.run_until_parked();
    cx.dispatch_action(Export);
    cx.simulate_new_path_selection(|_| Some(second.clone()));
    cx.run_until_parked();

    assert!(first.exists(), "the first export wrote its file");
    assert!(
        second.exists(),
        "a later export runs once the first finished"
    );
}

#[test]
fn test_a_failed_atomic_write_leaves_the_old_file_whole_and_no_temp_file() {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let target = directory.path().join("session.jsonl");
    std::fs::write(&target, "old contents\n").expect("the old file must be written");

    let result = write_atomic(&target, |writer| {
        writer.write_all(b"half a line")?;
        Err(std::io::Error::other("the export broke off"))
    });

    assert!(result.is_err(), "the failure reaches the caller");
    assert_eq!(
        std::fs::read_to_string(&target).expect("the old file is still there"),
        "old contents\n"
    );
    let entries = std::fs::read_dir(directory.path())
        .expect("the folder must list")
        .count();
    assert_eq!(entries, 1, "the temp file is removed");
}
