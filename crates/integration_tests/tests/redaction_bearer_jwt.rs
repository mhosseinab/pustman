//! Redaction of the two token auths `redaction.rs` does not really exercise: a Bearer
//! token (there the request's Bearer header is replaced by the Basic credential before
//! the wire) and a JWT placed in the query. Each send goes through the production path
//! (`HttpClient::send_request` → history → `console::record_outcome`) against an echo
//! transport that answers with the request's URL and headers, so the response side
//! carries the token too.
//!
//! Fixture values are obviously fake (`.agents/rules/tests.md`).

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{
    ApiKeyLocation, Auth, Body, Environment, HttpRequest, ItemId, JwtAlgorithm, JwtBearerAuth,
    Method, Request, Variable, VariableKind, Workspace,
};
use console::har::export_har;
use console::{ConsoleEntry, ConsoleStore, export_text, record_outcome};
use futures::FutureExt;
use futures::future::BoxFuture;
use gpui::{AppContext, TestAppContext};
use http_engine::{
    Header, HistoryRecorder, HttpClient, ResolvedRequest, Response, ResponseBody, SendInput,
    SendOutcome, Transport, TransportError,
};
use secrets::{MemorySecretStore, SecretKey};
use storage::{HistoryEntry, LocalStore};
use variables::{ScopeKind, ScopeStack};
use workspace_store::{FORMAT_VERSION, Item, ItemBody};

const SECRET_KEY: &str = "bearerSecret";
const SECRET_VALUE: &str = "bearer-var-REDACTED-example";
const LITERAL_TOKEN: &str = "bearer-literal-REDACTED-example";
const JWT_SECRET: &str = "jwt-hmac-REDACTED-example";
const WORKSPACE: &str = "workspace-under-test";

#[gpui::test]
async fn a_bearer_token_from_a_secret_variable_reaches_no_sink(cx: &mut TestAppContext) {
    let scratch = tempfile::tempdir().expect("the scratch directory opens");
    let workspace_root = scratch.path().join("workspace");
    let request = bearer_request(&format!("{{{{{SECRET_KEY}}}}}"));
    save_fixture_workspace(&workspace_root, &request);

    let sinks = send_through_every_sink(cx, scratch.path(), request).await;
    assert_eq!(
        sinks.wire_authorization.as_deref(),
        Some(format!("Bearer {SECRET_VALUE}").as_str()),
        "the token really went out as a Bearer header, or this test proves nothing"
    );
    sinks.assert_absent(SECRET_VALUE);
    for (path, bytes) in read_all_files(&workspace_root) {
        assert!(
            !contains(&bytes, SECRET_VALUE.as_bytes()),
            "the workspace file {} leaked the Bearer token",
            path.display()
        );
    }
}

#[gpui::test]
async fn a_bearer_token_typed_into_the_auth_tab_reaches_no_sink(cx: &mut TestAppContext) {
    let scratch = tempfile::tempdir().expect("the scratch directory opens");
    let sinks = send_through_every_sink(cx, scratch.path(), bearer_request(LITERAL_TOKEN)).await;
    assert_eq!(
        sinks.wire_authorization.as_deref(),
        Some(format!("Bearer {LITERAL_TOKEN}").as_str()),
        "the token really went out as a Bearer header, or this test proves nothing"
    );
    sinks.assert_absent(LITERAL_TOKEN);
}

#[gpui::test]
async fn a_jwt_placed_in_the_query_is_masked_in_the_stored_console_entry(cx: &mut TestAppContext) {
    let scratch = tempfile::tempdir().expect("the scratch directory opens");
    let request = HttpRequest {
        auth: Auth::JwtBearer(JwtBearerAuth {
            algorithm: JwtAlgorithm::Hs256,
            secret_or_key: JWT_SECRET.to_string(),
            payload: "{\"sub\":\"tester\"}".to_string(),
            add_to: ApiKeyLocation::Query,
            ..JwtBearerAuth::default()
        }),
        ..bearer_request("")
    };
    let sinks = send_through_every_sink(cx, scratch.path(), request).await;
    let token = sinks
        .wire_url
        .query_pairs()
        .find(|(name, _)| name == "token")
        .map(|(_, value)| value.into_owned())
        .expect("the JWT went out in the `token` query parameter");
    assert_eq!(
        token.split('.').count(),
        3,
        "the query carries a signed JWT"
    );

    let entry = sinks
        .entries
        .first()
        .expect("the send lands a Console entry");
    for (field, text) in [
        ("url", entry.url.as_str()),
        ("raw_request", entry.raw_request.as_str()),
        ("raw_response", entry.raw_response.as_str()),
    ] {
        assert!(
            !text.contains(&token),
            "the stored Console entry's {field} leaked the JWT"
        );
    }
    assert!(
        entry.url.contains("token="),
        "the masked entry still names the query parameter: {}",
        entry.url
    );
    sinks.assert_absent(&token);
    sinks.assert_absent(JWT_SECRET);
}

/// What one send left in each sink, gathered after the send.
struct Sinks {
    wire_url: url::Url,
    wire_authorization: Option<String>,
    entries: Vec<ConsoleEntry>,
    export: String,
    har: String,
    rows: Vec<HistoryEntry>,
    database: Vec<u8>,
}

impl Sinks {
    fn assert_absent(&self, secret: &str) {
        let needle = secret.as_bytes();
        for entry in &self.entries {
            for (field, text) in [
                ("url", entry.url.as_str()),
                ("raw_request", entry.raw_request.as_str()),
                ("raw_response", entry.raw_response.as_str()),
            ] {
                assert!(
                    !text.contains(secret),
                    "the stored Console entry's {field} leaked the secret"
                );
            }
        }
        assert!(!self.export.is_empty(), "the export renders the entry");
        assert!(
            !self.export.contains(secret),
            "the Console export leaked the secret"
        );
        assert!(!self.har.is_empty(), "the HAR export renders the entry");
        assert!(
            !self.har.contains(secret),
            "the HAR export leaked the secret"
        );
        for row in &self.rows {
            assert!(
                !contains(&row_bytes(row), needle),
                "the stored history row leaked the secret"
            );
        }
        assert!(
            !contains(&self.database, needle),
            "the SQLite file leaked the secret"
        );
    }
}

async fn send_through_every_sink(
    cx: &mut TestAppContext,
    scratch: &Path,
    request: HttpRequest,
) -> Sinks {
    let database_path = scratch.join("local-store.sqlite");
    let mut local = LocalStore::open(&database_path).expect("the local store opens");
    local.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(local));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let transport = EchoTransport { seen: seen.clone() };
    let client = cx.new(|_| HttpClient::new(Arc::new(transport)));
    client.update(cx, |client, _| {
        client.set_history(HistoryRecorder::new(store.clone(), WORKSPACE));
    });
    let input = SendInput {
        request,
        ancestors: Vec::new(),
        scopes: scopes(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(no_secrets),
    };
    let outcome: SendOutcome = client
        .update(cx, |client, cx| client.send_request(input, cx))
        .await
        .expect("the send succeeds");
    assert_eq!(
        outcome.secrets_used.refused_count(),
        0,
        "every fixture secret must be maskable, or this test proves nothing"
    );
    cx.run_until_parked();
    let database = std::fs::read(&database_path).expect("the database file reads");

    let (entries, export, har) = cx.update(|cx| {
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
        let export = export_text(&entries, &outcome.secrets_used);
        let har = export_har(&entries, &outcome.secrets_used, false);
        assert!(har.warning.is_none(), "every secret was masked");
        (entries, export, har.json)
    });
    assert_eq!(entries.len(), 1, "the send lands exactly one Console entry");
    let rows = store
        .lock()
        .expect("the lock is free")
        .history()
        .search(WORKSPACE, "")
        .expect("the rows list");
    assert_eq!(rows.len(), 1, "the send is recorded exactly once");

    let wire = seen
        .lock()
        .expect("the lock is free")
        .first()
        .cloned()
        .expect("the transport saw the request");
    Sinks {
        wire_url: wire.url.clone(),
        wire_authorization: wire
            .headers
            .iter()
            .chain(&wire.auto_headers)
            .find(|header| header.name.eq_ignore_ascii_case("authorization"))
            .map(|header| header.value.clone()),
        entries,
        export,
        har,
        rows,
        database,
    }
}

/// An echo server: records each request and answers with its URL and headers as JSON.
struct EchoTransport {
    seen: Arc<Mutex<Vec<ResolvedRequest>>>,
}

impl Transport for EchoTransport {
    fn send(
        &self,
        request: ResolvedRequest,
    ) -> BoxFuture<'static, Result<Response, TransportError>> {
        if let Ok(mut seen) = self.seen.lock() {
            seen.push(request.clone());
        }
        async move {
            let headers: BTreeMap<&str, &str> = request
                .headers
                .iter()
                .chain(&request.auto_headers)
                .map(|header| (header.name.as_str(), header.value.as_str()))
                .collect();
            let echo = serde_json::json!({
                "url": request.url.as_str(),
                "headers": headers,
            })
            .to_string();
            let mut response = Response::new(200, "OK", ResponseBody::Bytes(echo.into_bytes()));
            response.headers = vec![Header::new("Content-Type", "application/json")];
            Ok(response)
        }
        .boxed()
    }
}

fn bearer_request(token: &str) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "Send with a token".to_string(),
        method: Method::Get,
        url: "https://api.example.test/users".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Bearer {
            token: Some(token.to_string()),
            extra: BTreeMap::new(),
        },
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn secret_variable() -> Variable {
    Variable {
        key: SECRET_KEY.to_string(),
        value: Some(SECRET_VALUE.to_string()),
        kind: VariableKind::Secret,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::with_local_values(BTreeMap::from([(
        SECRET_KEY.to_string(),
        SECRET_VALUE.to_string(),
    )]));
    scopes.push(ScopeKind::Environment, vec![secret_variable()]);
    scopes
}

fn no_secrets(_kind: ScopeKind, _name: &str) -> Option<SecretKey> {
    None
}

/// The workspace the variable form of the send lives in: `pustman.json`, the environment
/// holding the secret and the request referencing it.
fn save_fixture_workspace(root: &Path, request: &HttpRequest) {
    let items = [
        Item {
            body: ItemBody::Workspace(Workspace {
                id: ItemId::new(),
                name: "Bearer fixture".to_string(),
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
            body: ItemBody::Request(Request::Http(request.clone())),
            dir: PathBuf::from("collections/users-api"),
            path: None,
        },
    ];
    for item in &items {
        workspace_store::save_item(root, item).expect("the item saves");
    }
}

fn row_bytes(entry: &HistoryEntry) -> Vec<u8> {
    let mut bytes = entry.target.clone().into_bytes();
    bytes.extend_from_slice(entry.request_json.to_string().as_bytes());
    if let Some(summary) = &entry.response_summary_json {
        bytes.extend_from_slice(summary.to_string().as_bytes());
    }
    if let Some(prefix) = &entry.response_body_prefix {
        bytes.extend_from_slice(prefix);
    }
    bytes
}

fn read_all_files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    collect_files(root, root, &mut files);
    assert!(!files.is_empty(), "the workspace holds files");
    files
}

fn collect_files(root: &Path, dir: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).expect("the directory reads") {
        let path = entry.expect("the directory entry reads").path();
        if path.is_dir() {
            collect_files(root, &path, files);
        } else {
            let relative = path
                .strip_prefix(root)
                .expect("the file is under the root")
                .to_path_buf();
            files.push((relative, std::fs::read(&path).expect("the file reads")));
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}
