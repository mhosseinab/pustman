//! The redaction NFR's "export HAR" leg (PRD §10, REQ-CON-05): one send whose secret is
//! used in the URL query, a header, the Basic password, a Bearer token and the JSON body,
//! answered by an echo of the request, then exported as HAR the way the Console's export
//! dialog does by default (`include_secrets = false`). Neither the secret nor its derived
//! base64 Basic credential may appear in the HAR text, the workspace files or the SQLite
//! file. `redaction.rs` pins the other sinks and is left as it is.
//!
//! Fixture values are obviously fake (`.agents/rules/tests.md`).

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{
    Auth, Body, Environment, HttpRequest, ItemId, KeyValue, Method, RawLanguage, Request, Variable,
    VariableKind, Workspace,
};
use base64::Engine;
use console::har::export_har;
use console::{ConsoleEntry, ConsoleStore, record_outcome};
use gpui::{AppContext, TestAppContext};
use http_engine::{FakeTransport, HistoryRecorder, HttpClient, SendInput};
use secrets::{MemorySecretStore, SecretKey};
use storage::LocalStore;
use variables::{ScopeKind, ScopeStack};
use workspace_store::{FORMAT_VERSION, Item, ItemBody};

const SECRET: &str = "S3cr3t-Value-123";
const SECRET_KEY: &str = "secretToken";
const USERNAME: &str = "user";
const WORKSPACE: &str = "workspace-under-test";

#[gpui::test]
async fn redaction_har_export_contains_no_secret_values(cx: &mut TestAppContext) {
    let scratch = tempfile::tempdir().expect("the scratch directory opens");
    let workspace_root = scratch.path().join("workspace");
    let database_path = scratch.path().join("local-store.sqlite");
    save_fixture_workspace(&workspace_root);

    let mut store = LocalStore::open(&database_path).expect("the local store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));

    let transport = FakeTransport::with_response(cx.executor(), 200, echo_body());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    client.update(cx, |client, _| {
        client.set_history(HistoryRecorder::new(store.clone(), WORKSPACE));
    });
    let outcome = client
        .update(cx, |client, cx| client.send_request(send_input(), cx))
        .await
        .expect("the send succeeds");
    assert_eq!(
        outcome.secrets_used.refused_count(),
        0,
        "the fixture secret must be maskable, or this test proves nothing"
    );

    let har = cx.update(|cx| {
        let init = settings::SettingsStore::init(cx, None);
        assert_eq!(init, Ok(()), "the store starts from the bundled defaults");
        console::init(cx);
        record_outcome(&outcome, cx);
        let entries: Vec<ConsoleEntry> = cx
            .global::<ConsoleStore>()
            .entries()
            .iter()
            .cloned()
            .collect();
        assert_eq!(entries.len(), 1, "the send lands exactly one Console entry");
        export_har(&entries, &outcome.secrets_used, false)
    });
    assert!(har.warning.is_none(), "every secret was masked");
    let document: serde_json::Value =
        serde_json::from_slice(har.json.as_bytes()).expect("the HAR is JSON");
    let har_entries = document
        .pointer("/log/entries")
        .and_then(serde_json::Value::as_array)
        .expect("the HAR has an entries array");
    assert_eq!(har_entries.len(), 1, "the HAR records the one exchange");
    assert!(
        har.json.contains("api.example.test"),
        "the HAR carries the request, so the scan below is meaningful"
    );
    assert_no_secret(har.json.as_bytes(), "the HAR export");

    let database_bytes = std::fs::read(&database_path).expect("the database file reads");
    assert_no_secret(&database_bytes, "the SQLite file");
    for (path, bytes) in read_all_files(&workspace_root) {
        assert_no_secret(&bytes, &format!("the workspace file {}", path.display()));
    }
}

fn fixture_request() -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "Send with the secret".to_string(),
        method: Method::Post,
        url: "https://api.example.test/users?token={{secretToken}}".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: vec![
            key_value("X-Api-Key", "{{secretToken}}"),
            key_value("Authorization", "Bearer {{secretToken}}"),
        ],
        body: Body::Raw {
            language: RawLanguage::Json,
            text: "{\"password\": \"{{secretToken}}\"}".to_string(),
            extra: BTreeMap::new(),
        },
        auth: Auth::Basic {
            username: Some(USERNAME.to_string()),
            password: Some("{{secretToken}}".to_string()),
            extra: BTreeMap::new(),
        },
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn key_value(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.to_string(),
        value: Some(value.to_string()),
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    }
}

fn secret_variable() -> Variable {
    Variable {
        key: SECRET_KEY.to_string(),
        value: Some(SECRET.to_string()),
        kind: VariableKind::Secret,
        enabled: true,
        description: Some("the fixture's secret".to_string()),
        extra: BTreeMap::new(),
    }
}

fn save_fixture_workspace(root: &Path) {
    let items = [
        Item {
            body: ItemBody::Workspace(Workspace {
                id: ItemId::new(),
                name: "HAR redaction fixture".to_string(),
                format_version: FORMAT_VERSION.to_string(),
                extra: BTreeMap::new(),
            }),
            dir: PathBuf::new(),
            path: None,
        },
        Item {
            body: ItemBody::Environment(Environment {
                id: ItemId::new(),
                name: "Local".to_string(),
                variables: vec![secret_variable()],
                extra: BTreeMap::new(),
            }),
            dir: PathBuf::from("environments"),
            path: None,
        },
        Item {
            body: ItemBody::Request(Request::Http(fixture_request())),
            dir: PathBuf::from("collections/users-api"),
            path: None,
        },
    ];
    for item in &items {
        workspace_store::save_item(root, item).expect("the item saves");
    }
}

fn send_input() -> SendInput {
    let mut scopes = ScopeStack::with_local_values(BTreeMap::from([(
        SECRET_KEY.to_string(),
        SECRET.to_string(),
    )]));
    scopes.push(ScopeKind::Environment, vec![secret_variable()]);
    SendInput {
        request: fixture_request(),
        ancestors: Vec::new(),
        scopes,
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(no_secrets),
    }
}

/// The secret carries a local value, so the keychain is never consulted.
fn no_secrets(_kind: ScopeKind, _name: &str) -> Option<SecretKey> {
    None
}

/// An httpbin-style echo: the response side every redaction must survive.
fn echo_body() -> String {
    serde_json::json!({
        "url": format!("https://api.example.test/users?token={SECRET}"),
        "headers": {
            "X-Api-Key": SECRET,
            "Authorization": format!("Basic {}", basic_credential()),
        },
        "body": format!("{{\"password\": \"{SECRET}\"}}"),
    })
    .to_string()
}

/// Independent oracle for the wire's Basic credential.
fn basic_credential() -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("{USERNAME}:{SECRET}"))
}

fn read_all_files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("the directory reads") {
            let path = entry.expect("the directory entry reads").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("the file reads");
                let relative = path
                    .strip_prefix(root)
                    .expect("the file is under the root")
                    .to_path_buf();
                files.push((relative, bytes));
            }
        }
    }
    files
}

fn assert_no_secret(haystack: &[u8], sink: &str) {
    let encoded = basic_credential();
    for (what, needle) in [
        ("the secret value", SECRET.as_bytes()),
        ("the base64 Basic credential", encoded.as_bytes()),
    ] {
        assert!(
            !haystack
                .windows(needle.len())
                .any(|window| window == needle),
            "{sink} leaked {what}"
        );
    }
}
