//! OAuth 2.0 tokens in the redaction fixture (PRD §10 "Redaction test", §11,
//! REQ-HTTP-07, REQ-NFR-04): every credential an OAuth 2.0 flow handles stays in the
//! keychain and leaves no form of itself in any persistence surface.
//!
//! One scenario, through the real code: a confidential client's authorization code flow
//! with PKCE against the local test IdP (`support/oauth_idp.rs`, the real
//! `oauth2_pkce::authorize` and its loopback listener), the token set saved through the
//! client's registry under the app's workspace key, then one send whose token is about to
//! expire — so the real send path refreshes it first (rotating the refresh token) — to a
//! protected endpoint that echoes the `Authorization` it received, recorded in History
//! and the Console the production way. The client secret is a secret variable resolved
//! from the keychain (`pustman::scope_wiring::secret_key`), and the request's
//! `token_ref` is written back to the workspace file as the UI may.
//!
//! The credentials hunted: both access tokens, both refresh tokens, the client secret,
//! its `client_secret_basic` credential, the authorization code and the PKCE verifier —
//! each in its literal, base64 (standard and url-safe, padded or not), form-encoded,
//! path-segment-encoded and JSON-escaped forms. The sinks: every file under the
//! workspace, the SQLite database's bytes (main file, `-wal` and `-shm`), the stored
//! history rows, the stored Console entries and the Console's text export.
//!
//! Not sinks here, and why: the Console has no HAR export yet (only `export_text`); the
//! app never writes the user settings file (the `settings` crate only reads it) and the
//! app's own key-value state lives in the SQLite file scanned below. The cookie jar is
//! local state exempt by REQ-WSP-06 (`redaction.rs`), and the provider sets no cookie.
//!
//! Fixture values are obviously fake (`.agents/rules/tests.md`).

#![allow(clippy::expect_used)]

// Shared with `oauth_pkce.rs`; each test binary uses a different part of it.
#[allow(dead_code)]
#[path = "support/oauth_idp.rs"]
mod oauth_idp;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{
    Auth, Body, ClientAuthentication, Environment, HttpRequest, ItemId, Method, OAuth2Auth,
    OAuth2Grant, Request, Variable, VariableKind, Workspace,
};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use console::{ConsoleEntry, ConsoleStore, export_text, record_outcome};
use gpui::{AppContext, TestAppContext};
use http_engine::oauth2_pkce::authorize;
use http_engine::oauth2_tokens::{token_key, token_ref};
use http_engine::{HistoryRecorder, HttpClient, ReqwestTransport, SendInput, SendOwner};
use oauth_idp::{API_GREETING, CLIENT_ID, CLIENT_SECRET, FakeBrowser, TestIdp, runtime};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::{HistoryEntry, LocalStore};
use variables::{DynamicValues, ScopeKind, ScopeStack};
use workspace_store::{FORMAT_VERSION, Item, ItemBody};

/// The secret variable the request's client secret references.
const CLIENT_SECRET_VARIABLE: &str = "oauthClientSecret";

/// The workspace on disk: `pustman.json`, the environment and the OAuth 2.0 request.
struct Fixture {
    workspace_id: ItemId,
    environment_id: ItemId,
    request: HttpRequest,
    request_item: Item,
}

fn oauth_request(idp: &TestIdp) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "Who am I".to_string(),
        method: Method::Get,
        url: idp.api_url(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::OAuth2(OAuth2Auth {
            grant: OAuth2Grant::AuthorizationCode {
                auth_url: idp.authorize_url(),
                use_pkce: true,
            },
            token_url: idp.token_url(),
            client_id: CLIENT_ID.to_string(),
            client_secret: format!("{{{{{CLIENT_SECRET_VARIABLE}}}}}"),
            scope: "profile".to_string(),
            client_authentication: ClientAuthentication::Header,
            ..OAuth2Auth::default()
        }),
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// The environment's secret variable: no value in the file, the value in the keychain.
fn client_secret_variable() -> Variable {
    Variable {
        key: CLIENT_SECRET_VARIABLE.to_string(),
        value: None,
        kind: VariableKind::Secret,
        enabled: true,
        description: Some("the OAuth 2.0 client secret".to_string()),
        extra: BTreeMap::new(),
    }
}

fn save_fixture(root: &Path, idp: &TestIdp) -> Fixture {
    let workspace_id = ItemId::new();
    let environment_id = ItemId::new();
    let request = oauth_request(idp);
    let items = [
        Item {
            body: ItemBody::Workspace(Workspace {
                id: workspace_id,
                name: "OAuth redaction fixture".to_string(),
                format_version: FORMAT_VERSION.to_string(),
                extra: BTreeMap::new(),
            }),
            dir: PathBuf::new(),
            path: None,
        },
        Item {
            body: ItemBody::Environment(Environment {
                id: environment_id,
                name: "Local".to_string(),
                variables: vec![client_secret_variable()],
                extra: BTreeMap::new(),
            }),
            dir: PathBuf::from("environments"),
            path: None,
        },
    ];
    for item in &items {
        workspace_store::save_item(root, item).expect("the item saves");
    }
    let mut request_item = Item {
        body: ItemBody::Request(Request::Http(request.clone())),
        dir: PathBuf::from("collections/oauth-api"),
        path: None,
    };
    let saved = workspace_store::save_item(root, &request_item).expect("the request saves");
    request_item.path = Some(saved);
    Fixture {
        workspace_id,
        environment_id,
        request,
        request_item,
    }
}

fn oauth2_of(request: &HttpRequest) -> &OAuth2Auth {
    let Auth::OAuth2(auth) = &request.auth else {
        panic!("the fixture request uses OAuth 2.0");
    };
    auth
}

/// Every spelling of `value` an encoder in some sink could produce.
fn forms_of(value: &str) -> Vec<(&'static str, String)> {
    let mut path = url::Url::parse("https://oracle.example.test/").expect("a valid URL");
    if let Ok(mut segments) = path.path_segments_mut() {
        segments.push(value);
    }
    let json = serde_json::to_string(value).expect("a string serializes");
    vec![
        ("literal", value.to_string()),
        ("base64", STANDARD.encode(value)),
        ("unpadded base64", STANDARD_NO_PAD.encode(value)),
        ("base64url", URL_SAFE.encode(value)),
        ("unpadded base64url", URL_SAFE_NO_PAD.encode(value)),
        (
            "form-encoded",
            url::form_urlencoded::byte_serialize(value.as_bytes()).collect(),
        ),
        (
            "path-segment-encoded",
            path.path().trim_start_matches('/').to_string(),
        ),
        ("JSON-escaped", json.trim_matches('"').to_string()),
    ]
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// The credentials to hunt, by name, each with every form of itself.
struct Hunt(Vec<(String, Vec<(&'static str, String)>)>);

impl Hunt {
    fn new(credentials: &[(&str, &str)]) -> Self {
        Self(
            credentials
                .iter()
                .map(|(name, value)| (name.to_string(), forms_of(value)))
                .collect(),
        )
    }

    /// The (credential, form) pairs found in `haystack`.
    fn found_in(&self, haystack: &[u8]) -> Vec<String> {
        let mut found = Vec::new();
        for (name, forms) in &self.0 {
            for (form, needle) in forms {
                if contains(haystack, needle.as_bytes()) {
                    found.push(format!("{name} ({form})"));
                }
            }
        }
        found
    }

    fn assert_absent(&self, haystack: &[u8], sink: &str) {
        let found = self.found_in(haystack);
        assert!(found.is_empty(), "{sink} leaked {}", found.join(", "));
    }
}

/// The response body as received, before any redaction.
fn response_bytes(response: &http_engine::Response) -> Vec<u8> {
    match &response.body {
        http_engine::ResponseBody::Bytes(bytes) => bytes.clone(),
        _ => panic!("the API's small answer stays in memory"),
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

fn collect_files(dir: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).expect("the directory reads") {
        let path = entry.expect("the directory entry reads").path();
        if path.is_dir() {
            collect_files(&path, files);
        } else {
            let bytes = std::fs::read(&path).expect("the file reads");
            files.push((path, bytes));
        }
    }
}

/// The SQLite database and its write-ahead log and shared-memory files, as they exist.
fn database_files(database: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    ["", "-wal", "-shm", "-journal"]
        .iter()
        .map(|suffix| PathBuf::from(format!("{}{suffix}", database.display())))
        .filter(|path| path.exists())
        .map(|path| {
            let bytes = std::fs::read(&path).expect("the database file reads");
            (path, bytes)
        })
        .collect()
}

#[gpui::test]
async fn oauth_tokens_never_persist_outside_keychain(cx: &mut TestAppContext) {
    // The flow and the send cross real loopback sockets on the test's tokio runtime.
    cx.executor().allow_parking();
    let runtime = runtime();
    // The first token expires within the 30 s refresh margin, so the send refreshes it.
    let idp = TestIdp::start(&runtime, Some(CLIENT_SECRET), 5);
    let scratch = tempfile::tempdir().expect("the scratch directory opens");
    let workspace_root = scratch.path().join("workspace");
    let database_path = scratch.path().join("local-store.sqlite");
    let fixture = save_fixture(&workspace_root, &idp);

    // The installation's keys, derived by the app's own code.
    let canonical = std::fs::canonicalize(&workspace_root).expect("the workspace exists");
    let installation =
        pustman::scope_wiring::workspace_key(&fixture.workspace_id.to_string(), &canonical);
    let secret_key = {
        let installation = installation.clone();
        let scope_id = fixture.environment_id.to_string();
        move |_kind: ScopeKind, name: &str| -> Option<SecretKey> {
            pustman::scope_wiring::secret_key(&installation, &scope_id, name).ok()
        }
    };
    let keychain = Arc::new(MemorySecretStore::new());
    let client_secret_key =
        secret_key(ScopeKind::Environment, CLIENT_SECRET_VARIABLE).expect("a valid key");
    keychain
        .set(&client_secret_key, &SecretValue::new(CLIENT_SECRET))
        .expect("the client secret is stored");

    // Obtain, with the auth resolved as the editor resolves it: the client secret from
    // the keychain.
    let mut resolved_auth = oauth2_of(&fixture.request).clone();
    let scopes_with_secret = {
        let mut scopes = ScopeStack::with_local_values(BTreeMap::from([(
            CLIENT_SECRET_VARIABLE.to_string(),
            keychain
                .get(&client_secret_key)
                .expect("the secret reads")
                .expose()
                .to_string(),
        )]));
        scopes.push(ScopeKind::Environment, vec![client_secret_variable()]);
        scopes
    };
    resolved_auth.client_secret = variables::resolve(
        &resolved_auth.client_secret,
        &scopes_with_secret,
        &mut DynamicValues::new(),
    )
    .expect("the client secret resolves")
    .text;
    assert_eq!(resolved_auth.client_secret, CLIENT_SECRET);

    let transport = Arc::new(ReqwestTransport::new(runtime.handle().clone()));
    let browser = FakeBrowser::default();
    let obtained = authorize(
        &resolved_auth,
        transport.as_ref(),
        runtime.handle(),
        browser.opener(runtime.handle().clone()),
    )
    .await
    .expect("the flow yields a token");
    let first_refresh = obtained
        .refresh_token
        .clone()
        .expect("the provider issued a refresh token");
    assert_eq!(
        browser.visits().await.len(),
        1,
        "the browser came back once"
    );

    // Store, and write the one reference the UI may write back into the workspace file.
    let token_entry = token_key(&installation, &fixture.request.id, &resolved_auth.grant)
        .expect("a valid token key");
    let store = {
        let mut store = LocalStore::open(&database_path).expect("the local store opens");
        store.migrate().expect("the schema migrates");
        Arc::new(Mutex::new(store))
    };
    let client = cx.new(|_| {
        let mut client = HttpClient::new(transport.clone());
        client.set_workspace_key(installation.clone());
        client.set_workspace_root(workspace_root.clone());
        client.set_history(HistoryRecorder::new(
            store.clone(),
            fixture.workspace_id.to_string(),
        ));
        client
    });
    let registry = client.read_with(cx, |client, _| client.oauth2_tokens());
    registry
        .save(keychain.as_ref(), &token_entry, &resolved_auth, &obtained)
        .expect("the token is saved in the keychain");
    let mut request = fixture.request.clone();
    if let Auth::OAuth2(auth) = &mut request.auth {
        auth.token_ref =
            Some(token_ref(&installation, &request.id, &auth.grant).expect("a valid token ref"));
    }
    let mut request_item = fixture.request_item.clone();
    request_item.body = ItemBody::Request(Request::Http(request.clone()));
    workspace_store::save_item(&workspace_root, &request_item).expect("the request resaves");

    // Send: the token is refreshed first, then sent; History records the send.
    let input = SendInput {
        request,
        ancestors: Vec::new(),
        scopes: {
            let mut scopes = ScopeStack::new();
            scopes.push(ScopeKind::Environment, vec![client_secret_variable()]);
            scopes
        },
        secrets: keychain.clone() as Arc<dyn SecretStore>,
        secret_key: Arc::new(secret_key),
    };
    let outcome = client
        .update(cx, |client, cx| {
            client.send_request_recorded_in(
                SendOwner::Shared,
                input,
                Some(installation.clone()),
                cx,
            )
        })
        .await
        .expect("the send completes");
    cx.run_until_parked();
    assert_eq!(
        outcome.response.status, 200,
        "the refreshed token is accepted"
    );
    assert_eq!(
        outcome.secrets_used.refused_count(),
        0,
        "every credential must be maskable, or this test proves nothing"
    );

    // What went over the wire, from the provider's own records.
    let token_requests = idp.token_requests();
    assert_eq!(token_requests.len(), 2, "the code exchange and one refresh");
    let (exchange, refresh) = (&token_requests[0], &token_requests[1]);
    assert_eq!((exchange.status, refresh.status), (200, 200));
    assert_eq!(refresh.field("grant_type"), Some("refresh_token"));
    assert_eq!(refresh.field("refresh_token"), Some(first_refresh.as_str()));
    let code = exchange
        .field("code")
        .expect("the code was redeemed")
        .to_string();
    let verifier = exchange
        .field("code_verifier")
        .expect("PKCE was used")
        .to_string();
    let basic_credential = exchange
        .authorization
        .as_deref()
        .and_then(|value| value.strip_prefix("Basic "))
        .expect("the client authenticated with client_secret_basic")
        .to_string();
    let api_requests = idp.api_requests();
    assert_eq!(api_requests.len(), 1, "one send reached the API");
    let refreshed_access = api_requests[0]
        .authorization
        .as_deref()
        .and_then(|value| value.strip_prefix("Bearer "))
        .expect("the API saw a bearer token")
        .to_string();
    assert_ne!(
        refreshed_access, obtained.access_token,
        "the send used the refreshed token"
    );

    // The keychain is where they all live: the refreshed set, with the rotated refresh
    // token. This also proves the hunt below can see a token when it is there.
    let stored = keychain.get(&token_entry).expect("the token entry exists");
    let stored_json: serde_json::Value =
        serde_json::from_slice(stored.expose().as_bytes()).expect("the entry is JSON");
    let rotated_refresh = stored_json
        .get("refresh_token")
        .and_then(serde_json::Value::as_str)
        .expect("the entry keeps a refresh token")
        .to_string();
    assert_eq!(
        stored_json
            .get("access_token")
            .and_then(serde_json::Value::as_str),
        Some(refreshed_access.as_str())
    );
    assert_ne!(
        rotated_refresh, first_refresh,
        "the refresh token was rotated"
    );

    let hunt = Hunt::new(&[
        ("the first access token", &obtained.access_token),
        ("the first refresh token", &first_refresh),
        ("the refreshed access token", &refreshed_access),
        ("the rotated refresh token", &rotated_refresh),
        ("the client secret", CLIENT_SECRET),
        ("the client_secret_basic credential", &basic_credential),
        ("the authorization code", &code),
        ("the PKCE code verifier", &verifier),
    ]);
    assert!(
        !hunt.found_in(stored.expose().as_bytes()).is_empty(),
        "positive control: the hunt finds the tokens in the keychain entry"
    );
    assert!(
        !hunt.found_in(&response_bytes(&outcome.response)).is_empty(),
        "positive control: the API echoed the token it received"
    );

    // Sink: the stored history rows.
    let rows = store
        .lock()
        .expect("the lock is free")
        .history()
        .search(&fixture.workspace_id.to_string(), "")
        .expect("the rows list");
    assert_eq!(rows.len(), 1, "the send is recorded exactly once");
    for row in &rows {
        hunt.assert_absent(&row_bytes(row), "the stored history row");
    }

    // Sink: the Console — its stored entries and the text export.
    let (entries, exported) = cx.update(|cx| {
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
        let exported = export_text(&entries, &outcome.secrets_used);
        (entries, exported)
    });
    assert_eq!(entries.len(), 1, "the send lands exactly one Console entry");
    for entry in &entries {
        assert!(
            entry.raw_response.contains(API_GREETING),
            "the Console entry records the exchange"
        );
        for (field, text) in [
            ("url", &entry.url),
            ("raw_request", &entry.raw_request),
            ("raw_response", &entry.raw_response),
        ] {
            hunt.assert_absent(text.as_bytes(), &format!("the Console entry's {field}"));
        }
    }
    assert!(!exported.is_empty(), "the export renders the entry");
    hunt.assert_absent(exported.as_bytes(), "the Console text export");

    // Sink: the SQLite database, every file of it, after every write.
    drop(client);
    cx.run_until_parked();
    let database = database_files(&database_path);
    assert!(
        database.iter().any(|(path, _)| *path == database_path),
        "the database file exists"
    );
    for (path, bytes) in &database {
        hunt.assert_absent(bytes, &format!("the database file {}", path.display()));
    }

    // Sink: every workspace file, last, so nothing written earlier escapes it.
    let mut files = Vec::new();
    collect_files(&workspace_root, &mut files);
    assert!(
        files.len() >= 3,
        "the workspace, environment and request files"
    );
    for (path, bytes) in &files {
        hunt.assert_absent(bytes, &format!("the workspace file {}", path.display()));
    }
}
