//! A cancelled send's row masks the secrets the send had substituted, as its response or
//! error row would. Fixture values are obviously fake (`.agents/rules/tests.md`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{Auth, Body, HttpRequest, ItemId, MASK, Method, SecretValues};
use storage::{HistoryEntry, LocalStore};

use crate::HistoryRecorder;

const WORKSPACE: &str = "workspace-under-test";

/// A literal token, typed into the request rather than referenced.
const LITERAL_TOKEN: &str = "TOKEN-REDACTED-literal";

fn request() -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "cancel test".to_string(),
        method: Method::Custom(LITERAL_TOKEN.to_string()),
        url: format!("https://example.test/users?key={LITERAL_TOKEN}"),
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

fn open_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn stored_rows(store: &Mutex<LocalStore>) -> Vec<HistoryEntry> {
    store
        .lock()
        .expect("the lock is free")
        .history()
        .search(WORKSPACE, "")
        .expect("the rows list")
}

#[test]
fn test_a_cancelled_row_masks_the_secrets_the_send_had_substituted() {
    let store = open_store();
    let recorder = HistoryRecorder::new(store.clone(), WORKSPACE);
    let request = request();
    let draft = recorder.draft(&request).expect("the draft builds");

    draft.note_secrets_used(&request, &SecretValues::from_values([LITERAL_TOKEN]));
    draft.record_cancelled();

    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1, "the cancelled send is recorded");
    let row = &rows[0];
    assert_eq!(
        row.method, MASK,
        "the method is masked as a response row masks it"
    );
    assert!(!row.target.contains(LITERAL_TOKEN), "{}", row.target);
    assert!(
        !row.request_json.to_string().contains(LITERAL_TOKEN),
        "{}",
        row.request_json
    );
}

#[test]
fn test_a_send_cancelled_before_it_substituted_anything_keeps_its_draft_row() {
    let store = open_store();
    let recorder = HistoryRecorder::new(store.clone(), WORKSPACE);
    let request = request();
    let draft = recorder.draft(&request).expect("the draft builds");

    draft.record_cancelled();

    let rows = stored_rows(&store);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].method, LITERAL_TOKEN, "no secret was known to mask");
}
