//! A session's History row is stored before its Console entry lands, so the
//! History panel — which re-reads when the Console changes — already lists the session
//! the moment it ends (rows never shift under the pointer a second later).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use api_model::{CloseReason, SecretValues, SessionEvent};
use console::ConsoleStore;
use gpui::{AppContext as _, TestAppContext};
use http_engine::{FakeTransport, HistoryRecorder, HttpClient};
use storage::LocalStore;
use ui::test_support::init_test;

use super::SessionRecording;
use crate::send::set_http_client;
use crate::websocket_editor::{fresh_websocket_request, http_shape};

const WORKSPACE: &str = "workspace-under-test";

#[gpui::test]
async fn test_session_history_row_is_stored_before_its_console_entry_lands(
    cx: &mut TestAppContext,
) {
    let mut local = LocalStore::open_in_memory().expect("the in-memory store opens");
    local.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(local));
    let transport = FakeTransport::new(cx.executor());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport)));
    client.update(cx, |client, _| {
        client.set_history(HistoryRecorder::new(store.clone(), WORKSPACE));
    });
    cx.update(init_test);
    cx.update(|cx| {
        console::init(cx);
        set_http_client(client, cx);
    });

    let rows_seen_by_console: Rc<RefCell<Vec<(usize, usize)>>> = Rc::default();
    let _observer = cx.update(|cx| {
        let seen = rows_seen_by_console.clone();
        let store = store.clone();
        cx.observe_global::<ConsoleStore>(move |cx| {
            let rows = store
                .lock()
                .expect("the lock is free")
                .history()
                .search(WORKSPACE, "")
                .expect("the rows list")
                .len();
            seen.borrow_mut()
                .push((cx.global::<ConsoleStore>().len(), rows));
        })
    });

    let mut request = fresh_websocket_request();
    request.url = "ws://127.0.0.1:9/echo".to_string();
    let mut recording = SessionRecording::new(
        "websocket",
        &request.url,
        http_shape(&request),
        SecretValues::new(),
    );
    recording.record(&SessionEvent::Closed {
        reason: CloseReason::Lost,
    });
    cx.update(|cx| recording.finish(cx));
    cx.run_until_parked();

    let seen = rows_seen_by_console.borrow();
    let first_entry = seen
        .iter()
        .find(|(entries, _)| *entries > 0)
        .expect("the session's Console entry landed");
    assert_eq!(
        first_entry.1, 1,
        "when the Console entry lands, History already holds the session's row"
    );
}
