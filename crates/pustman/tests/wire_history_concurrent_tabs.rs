//! Two request tabs sending at the same time through the app's one client each record
//! their own history row — exactly two, one per send, neither lost to the other nor
//! written twice (REQ-HIST-01, REQ-HTTP-12). The client is the `FakeTransport` one tests
//! install, and the store is shared with the test so the rows read back through `storage`.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, Body, HttpRequest, ItemId, Method};
use gpui::{AppContext, TestAppContext};
use http_engine::{FakeTransport, HttpClient};
use pustman::{StartupProblems, StoreLocation};
use request_editor::RequestEditor;
use request_editor::send::set_http_client;
use storage::LocalStore;
use workspace::Workspace;

/// The workspace the app records under (`pustman.rs`'s `WORKSPACE_ID`).
const WORKSPACE_ID: &str = "default";

const SLOW_URL: &str = "https://example.test/slow";
const FAST_URL: &str = "https://example.test/fast";

#[gpui::test]
fn two_tabs_sending_at_once_record_exactly_two_history_rows(cx: &mut TestAppContext) {
    let mut local = LocalStore::open_in_memory().expect("the in-memory store opens");
    local.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(local));
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store))));

    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_secs(2), 200, "slow");
    transport.push_response(Duration::from_secs(1), 201, "fast");
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(|cx| set_http_client(client, cx));

    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();

    let (first, second) = cx.update(|window, cx| {
        let mut editor = |url: &str| cx.new(|cx| RequestEditor::new(get(url), window, cx));
        (editor(SLOW_URL), editor(FAST_URL))
    });

    first.update(cx, |editor, cx| editor.start_send(cx));
    second.update(cx, |editor, cx| editor.start_send(cx));
    cx.run_until_parked();
    assert!(
        cx.read(|cx| first.read(cx).is_sending() && second.read(cx).is_sending()),
        "both sends are in flight at once"
    );

    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();

    assert_eq!(transport.requests().len(), 2, "each tab sent once");
    assert_eq!(transport.dropped(), 0, "neither send was cancelled");
    let mut targets: Vec<(String, String)> = store
        .lock()
        .expect("the lock is free")
        .history()
        .search(WORKSPACE_ID, "")
        .expect("the rows list")
        .into_iter()
        .map(|entry| (entry.method, entry.target))
        .collect();
    targets.sort();
    assert_eq!(
        targets,
        vec![
            (Method::Get.as_str().to_owned(), FAST_URL.to_owned()),
            (Method::Get.as_str().to_owned(), SLOW_URL.to_owned()),
        ],
        "exactly one row per concurrent send"
    );
}

fn get(url: &str) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "concurrent tab".to_string(),
        method: Method::Get,
        url: url.to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}
