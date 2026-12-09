//! A history retention prune that fails reaches the user end to end through the app's
//! wiring: the recorder's background report crosses to the foreground and lands as an
//! error toast on the attached workspace (REQ-HIST-04; AGENTS.md — errors reach the
//! user). The fault is real: the shared store's schema is rolled back to nothing after
//! startup, so the prune's delete has no table to run against.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{Auth, Body, HttpRequest, ItemId, Method};
use gpui::{AppContext, TestAppContext};
use http_engine::{FakeTransport, HttpClient, SendInput};
use pustman::{StartupProblems, StoreLocation};
use request_editor::send::set_http_client;
use secrets::MemorySecretStore;
use storage::LocalStore;
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use variables::ScopeStack;
use workspace::Workspace;

/// `http_engine`'s `PRUNE_FAILURE_MESSAGE` (crate-private there): the one fixed message
/// a failed prune reports.
const PRUNE_FAILURE_MESSAGE: &str = "Old request history entries could not be removed";

#[gpui::test]
fn a_failed_history_prune_shows_an_error_toast_on_the_workspace(cx: &mut TestAppContext) {
    let mut local = LocalStore::open_in_memory().expect("the in-memory store opens");
    local.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(local));
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store))));

    let transport = FakeTransport::with_response(cx.executor(), 200, b"pruned".to_vec());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport)));
    cx.update(|cx| set_http_client(client.clone(), cx));

    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    let toasts_before = cx.read(|cx| workspace.read(cx).toasts().read(cx).len());

    store
        .lock()
        .expect("the lock is free")
        .migrate_down_to(0)
        .expect("the schema rolls back");

    let _outcome = client.update(cx, |client, cx| client.send_request(send_input(), cx));
    cx.run_until_parked();
    draw_window(cx);

    let selector: &'static str =
        Box::leak(toast_message_selector(PRUNE_FAILURE_MESSAGE).into_boxed_str());
    assert!(
        cx.debug_bounds(selector).is_some(),
        "the failed prune is on screen as its toast"
    );
    assert_eq!(
        cx.read(|cx| workspace.read(cx).toasts().read(cx).len()),
        toasts_before + 1,
        "exactly one toast for the one failed prune"
    );
}

fn send_input() -> SendInput {
    SendInput {
        request: HttpRequest {
            id: ItemId::new(),
            name: "prune failure wire test".to_string(),
            method: Method::Get,
            url: "https://example.test/prune".to_string(),
            params: Vec::new(),
            path_variables: Vec::new(),
            headers: Vec::new(),
            body: Body::None,
            auth: Auth::Inherit,
            settings: None,
            examples: Vec::new(),
            extra: BTreeMap::new(),
        },
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_, _| None),
    }
}
