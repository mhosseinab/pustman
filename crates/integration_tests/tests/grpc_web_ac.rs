//! REQ-GRPC-07: gRPC-Web, direct and through an HTTP/1.1 proxy.
//!
//! - `grpc_web_ac`: a request saved with Transport gRPC-Web reopens in the running app
//!   (quick open from the workspace folder) and calls SayHello over gRPC-Web: OK (0),
//!   with response headers and trailers.
//! - `grpc_web_proxy_ac`: through a loopback forward proxy that speaks HTTP/1.1 only (it
//!   drops any tunnel opening with the HTTP/2 preface), unary and server-streaming calls
//!   succeed and the proxy logged both requests.
//! - `grpc_web_redaction_ac`: a keychain secret sent as `-bin` auth metadata over
//!   gRPC-Web appears in no workspace file, no local-store file and not in the Console
//!   export.
//!
//! The servers are grpc_client's test server behind tonic-web's `GrpcWebLayer`. Every
//! value is obviously fake.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use api_model::{
    Auth, Collection, DescriptorSource, Environment, GrpcRequest, ItemId, KeyValue,
    NetworkSettings, ProxyConfig, ProxyMode, ProxyScheme, Request, SecretValues, Variable,
    VariableKind,
};
use console::{ConsoleEntry, ConsoleStore, export_text};
use environment_picker::secret_values::{self, SecretInputs};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{Entity, TestAppContext, VisualTestContext};
use grpc_client::descriptors::{self as grpc_descriptors};
use grpc_client::grpc_web;
use grpc_client::test_server::{Reflection, TestServer};
use grpc_client::unary::GrpcResponse;
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::environment::SelectEnvironment;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use request_editor::grpc_editor::{Descriptors, GrpcEditor};
use request_editor::grpc_transport::GrpcTransport;
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::LocalStore;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tonic::body::Body;
use tonic::codegen::{Service, StdError, http};
use tonic::transport::server::TcpIncoming;
use tonic::transport::{Channel, Server};
use tonic_web::GrpcWebLayer;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const REQUEST_NAME: &str = "Greeter over web";
/// base64 of `token-REDACTED-example-s88c` (27 bytes, so no padding to vary).
const BIN_SECRET: &str = "dG9rZW4tUkVEQUNURUQtZXhhbXBsZS1zODhj";
const BIN_SECRET_DECODED: &str = "token-REDACTED-example-s88c";
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

type Calls = Arc<Mutex<Vec<(String, http::Version)>>>;

/// Forwards every call to the backend over HTTP/2, recording its path and the HTTP
/// version it arrived with.
#[derive(Clone)]
struct Gateway {
    backend: Channel,
    calls: Calls,
}

impl Service<http::Request<Body>> for Gateway {
    type Response = http::Response<Body>;
    type Error = StdError;
    type Future = BoxFuture<'static, Result<http::Response<Body>, StdError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), StdError>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        self.calls
            .lock()
            .expect("calls lock")
            .push((request.uri().path().to_string(), request.version()));
        *request.version_mut() = http::Version::HTTP_2;
        let mut backend = self.backend.clone();
        async move {
            std::future::poll_fn(|cx| backend.poll_ready(cx)).await?;
            backend.call(request).await.map_err(StdError::from)
        }
        .boxed()
    }
}

/// The test server behind `GrpcWebLayer`, HTTP/1.1 and HTTP/2 accepted.
struct WebServer {
    address: SocketAddr,
    calls: Calls,
    _backend: TestServer,
    task: JoinHandle<()>,
}

impl Drop for WebServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn web_server(reflection: Reflection) -> WebServer {
    let backend = TestServer::start(reflection)
        .await
        .expect("the gRPC test server starts");
    let channel = tonic::transport::Endpoint::from_shared(backend.url())
        .expect("backend url")
        .connect()
        .await
        .expect("the backend connects");
    let calls: Calls = Arc::new(Mutex::new(Vec::new()));
    let gateway = Gateway {
        backend: channel,
        calls: calls.clone(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let task = tokio::spawn(async move {
        let served = Server::builder()
            .accept_http1(true)
            .layer(GrpcWebLayer::new())
            .serve_with_incoming(gateway, TcpIncoming::from(listener))
            .await;
        assert!(served.is_ok(), "grpc-web gateway stopped: {served:?}");
    });
    WebServer {
        address,
        calls,
        _backend: backend,
        task,
    }
}

fn header<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

// ---------------------------------------------------------------------------------------
// The app: a workspace folder with a saved gRPC-Web request.
// ---------------------------------------------------------------------------------------

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    workspace_id: ItemId,
    environment_id: ItemId,
}

impl Fixture {
    fn secret_key(&self) -> SecretKey {
        let canonical = std::fs::canonicalize(&self.root).expect("the fixture folder exists");
        let workspace_key =
            pustman::scope_wiring::workspace_key(&self.workspace_id.to_string(), &canonical);
        SecretKey::new(workspace_key, self.environment_id.to_string(), "token")
            .expect("the fixture ids are valid keychain ids")
    }
}

fn save(root: &Path, item: Item) -> PathBuf {
    workspace_store::save_item(root, &item).expect("the fixture item is written")
}

/// A workspace with a "Dev" environment holding the secret `token`, and a collection
/// with one SayHello request to `target` saved with Transport gRPC-Web and `metadata`.
fn fixture(target: &str, metadata: Vec<KeyValue>) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().join("workspace");
    std::fs::create_dir_all(&root).expect("the workspace folder is created");
    let workspace_id = ItemId::new();
    let document = serde_json::json!({
        "id": workspace_id.to_string(),
        "name": "gRPC-Web workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let environment = Environment {
        id: ItemId::new(),
        name: "Dev".to_string(),
        variables: vec![Variable {
            key: "token".to_string(),
            value: None,
            kind: VariableKind::Secret,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
        extra: BTreeMap::new(),
    };
    let environment_id = environment.id;
    save(
        &root,
        Item {
            body: ItemBody::Environment(environment),
            dir: PathBuf::from("environments"),
            path: None,
        },
    );
    let mut request = GrpcRequest {
        id: ItemId::new(),
        name: REQUEST_NAME.to_string(),
        target: target.to_string(),
        service: "helloworld.Greeter".to_string(),
        method: "SayHello".to_string(),
        message: r#"{"name":"web"}"#.to_string(),
        metadata,
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: DescriptorSource::default(),
        extra: BTreeMap::new(),
    };
    GrpcTransport::GrpcWeb.apply(&mut request);
    let request_id = request.id;
    let collection_file = save(
        &root,
        Item {
            body: ItemBody::Collection(Collection {
                id: ItemId::new(),
                name: "Services".to_string(),
                description: None,
                auth: Auth::Inherit,
                variables: Vec::new(),
                order: vec![request_id],
                children: Vec::new(),
                extra: BTreeMap::new(),
            }),
            dir: PathBuf::from("collections"),
            path: None,
        },
    );
    let collection_dir = collection_file
        .parent()
        .expect("a collection file lives in its own directory")
        .to_path_buf();
    save(
        &root,
        Item {
            body: ItemBody::Request(Request::Grpc(request)),
            dir: collection_dir,
            path: None,
        },
    );
    Fixture {
        _directory: directory,
        root,
        workspace_id,
        environment_id,
    }
}

fn boot<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
    keychain: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(store))));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    cx.update(|_window, cx| secret_values::install_inputs(cx, SecretInputs { store: keychain }));
    draw_window(cx);
    (workspace, cx)
}

async fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let mut waited = Duration::ZERO;
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(waited < WAIT, "{what}");
        cx.executor().timer(POLL).await;
        waited += POLL;
    }
}

/// Open the fixture folder, select "Dev", reopen the saved request by quick open and
/// invoke SayHello. Returns the reopened editor once the call has finished.
async fn reopen_and_invoke(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    fixture: &Fixture,
    server: &WebServer,
) -> Entity<GrpcEditor> {
    let opener = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = fixture.root.clone();
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.open_folder(root, cx)));
    cx.run_until_parked();
    draw_window(cx);

    cx.dispatch_action(SelectEnvironment);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input("Dev");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);

    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(REQUEST_NAME);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    let editor = cx
        .read(|cx| {
            workspace
                .read(cx)
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<GrpcEditor>().ok())
        })
        .expect("quick open reopens the saved gRPC request");
    assert_eq!(
        cx.read(|cx| GrpcTransport::of(editor.read(cx).draft())),
        GrpcTransport::GrpcWeb,
        "the reopened request keeps Transport gRPC-Web"
    );

    wait_until(cx, "reflection never listed the server's methods", |cx| {
        cx.read(|cx| matches!(editor.read(cx).descriptors(), Descriptors::Loaded))
    })
    .await;
    let index = cx
        .read(|cx| {
            editor.read(cx).methods().iter().position(|method| {
                method.service == "helloworld.Greeter" && method.method == "SayHello"
            })
        })
        .expect("reflection lists helloworld.Greeter/SayHello");
    server.calls.lock().expect("calls lock").clear();
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.choose_method(index, window, cx);
            editor.invoke(cx);
        })
    });
    wait_until(cx, "the SayHello call never finished", |cx| {
        cx.read(|cx| !editor.read(cx).is_invoking())
    })
    .await;
    draw_window(cx);
    let error = cx.read(|cx| {
        editor
            .read(cx)
            .inline_error()
            .map(|error| error.message.clone())
    });
    assert_eq!(error, None, "the call shows no inline error");
    assert_eq!(
        server.calls.lock().expect("calls lock").clone(),
        vec![(
            String::from("/helloworld.Greeter/SayHello"),
            http::Version::HTTP_11
        )],
        "the call went out as gRPC-Web over HTTP/1.1"
    );
    editor
}

fn start_web_server(cx: &mut VisualTestContext) -> WebServer {
    let handle = cx.read(gpui_tokio::Tokio::handle);
    handle.block_on(web_server(Reflection::V1))
}

fn in_memory_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

#[gpui::test]
async fn grpc_web_ac_saved_request_reopens_and_says_hello_ok(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let store = in_memory_store();
    let (workspace, cx) = boot(cx, &store, Arc::new(MemorySecretStore::new()));
    let server = start_web_server(cx);
    let folder = fixture(&format!("http://{}", server.address), Vec::new());

    let editor = reopen_and_invoke(cx, &workspace, &folder, &server).await;

    let response: GrpcResponse = cx
        .read(|cx| editor.read(cx).last_response().cloned())
        .expect("SayHello answered");
    assert_eq!((response.status.code, response.status.code_name), (0, "OK"));
    let reply: serde_json::Value =
        serde_json::from_str(response.message_json.as_deref().expect("a reply message"))
            .expect("the reply is JSON");
    assert_eq!(reply, serde_json::json!({"message": "Hello web"}));
    assert!(
        header(&response.headers, "content-type")
            .is_some_and(|value| value.starts_with("application/grpc-web")),
        "headers: {:?}",
        response.headers
    );
    assert_eq!(
        header(&response.trailers, "grpc-status"),
        Some("0"),
        "trailers: {:?}",
        response.trailers
    );
    assert!(
        cx.debug_bounds("status-pill-0 OK").is_some(),
        "the response viewer's status pill reads \"0 OK\""
    );
}

// ---------------------------------------------------------------------------------------
// The HTTP/1.1-only forward proxy.
// ---------------------------------------------------------------------------------------

/// What the proxy saw: the first request line of every HTTP/1.1 tunnel, and how many
/// tunnels it dropped for opening with the HTTP/2 preface.
#[derive(Default)]
struct ProxyLog {
    request_lines: Vec<String>,
    refused_h2: usize,
}

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0";

/// A loopback HTTP CONNECT proxy that resolves every name to loopback and forwards only
/// HTTP/1.1: a tunnel whose first bytes are the HTTP/2 preface is closed.
async fn http1_only_proxy() -> (u16, Arc<Mutex<ProxyLog>>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let log = Arc::new(Mutex::new(ProxyLog::default()));
    let task = tokio::spawn({
        let log = log.clone();
        async move {
            while let Ok((client, _)) = listener.accept().await {
                tokio::spawn(tunnel(client, log.clone()));
            }
        }
    });
    (port, log, task)
}

async fn read_head(client: &mut TcpStream) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if client.read(&mut byte).await.ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    Some(head)
}

async fn tunnel(mut client: TcpStream, log: Arc<Mutex<ProxyLog>>) {
    let Some(head) = read_head(&mut client).await else {
        return;
    };
    let head = String::from_utf8_lossy(&head).into_owned();
    let Some(port) = head
        .strip_prefix("CONNECT ")
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|target| target.rsplit(':').next())
        .and_then(|port| port.parse::<u16>().ok())
    else {
        return;
    };
    let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", port)).await else {
        return;
    };
    if client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .is_err()
    {
        return;
    }
    let Some(first) = read_head(&mut client).await else {
        return;
    };
    if first.starts_with(H2_PREFACE) {
        log.lock().expect("proxy log lock").refused_h2 += 1;
        return;
    }
    let line = String::from_utf8_lossy(&first)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    log.lock().expect("proxy log lock").request_lines.push(line);
    if upstream.write_all(&first).await.is_err() {
        return;
    }
    tokio::io::copy_bidirectional(&mut client, &mut upstream)
        .await
        .ok();
}

fn fixture_pool() -> prost_reflect::DescriptorPool {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../grpc_client/tests/fixtures");
    grpc_descriptors::load(&grpc_descriptors::DescriptorSource::ProtoFiles {
        files: vec![
            fixtures.join("protos/helloworld.proto"),
            fixtures.join("protos/streaming.proto"),
        ],
        import_paths: vec![fixtures.join("protos"), fixtures.join("include")],
    })
    .expect("the fixture protos compile")
}

fn web_request(target: String, service: &str, method: &str, message: &str) -> GrpcRequest {
    let mut request = GrpcRequest {
        id: ItemId::new(),
        name: "proxied".into(),
        target,
        service: service.into(),
        method: method.into(),
        message: message.into(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: Default::default(),
        extra: Default::default(),
    };
    GrpcTransport::GrpcWeb.apply(&mut request);
    request
}

#[tokio::test]
async fn grpc_web_proxy_ac_unary_and_server_streaming_pass_an_http1_only_proxy() {
    let server = web_server(Reflection::Off).await;
    let (proxy_port, log, proxy_task) = http1_only_proxy().await;
    let network = NetworkSettings {
        proxy: ProxyConfig {
            mode: ProxyMode::Manual {
                scheme: ProxyScheme::Http,
                host: "127.0.0.1".into(),
                port: proxy_port,
                auth_secret: None,
            },
            no_proxy: Vec::new(),
        },
        ..NetworkSettings::default()
    };
    // A `.test` name: loopback targets always skip the proxy; the proxy dials loopback.
    let target = format!("grpc-web.example.test:{}", server.address.port());
    let pool = fixture_pool();

    let unary = grpc_web::call_unary(
        &web_request(
            target.clone(),
            "helloworld.Greeter",
            "SayHello",
            r#"{"name":"proxy"}"#,
        ),
        &pool,
        &network,
        None,
    )
    .await
    .expect("the unary call reaches a status");
    assert_eq!(unary.status.code_name, "OK", "{:?}", unary.status);
    let reply: serde_json::Value =
        serde_json::from_str(unary.message_json.as_deref().expect("a reply")).expect("json");
    assert_eq!(reply, serde_json::json!({"message": "Hello proxy"}));

    let streamed = grpc_web::call_server_streaming(
        &web_request(
            target,
            "streaming.Echo",
            "ServerStream",
            r#"{"payload":"p"}"#,
        ),
        &pool,
        &network,
        None,
    )
    .await
    .expect("the streaming call reaches a status");
    proxy_task.abort();
    assert_eq!(
        streamed.response.status.code_name, "OK",
        "{:?}",
        streamed.response.status
    );
    assert_eq!(streamed.messages.len(), 3, "{:?}", streamed.messages);

    let log = log.lock().expect("proxy log lock");
    assert_eq!(log.refused_h2, 0, "nothing tried HTTP/2 through the proxy");
    assert_eq!(
        log.request_lines,
        vec![
            String::from("POST /helloworld.Greeter/SayHello HTTP/1.1"),
            String::from("POST /streaming.Echo/ServerStream HTTP/1.1"),
        ],
        "the proxy forwarded both calls as HTTP/1.1"
    );
    assert_eq!(
        server
            .calls
            .lock()
            .expect("calls lock")
            .iter()
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>(),
        vec![
            String::from("/helloworld.Greeter/SayHello"),
            String::from("/streaming.Echo/ServerStream"),
        ]
    );
}

// ---------------------------------------------------------------------------------------
// Redaction.
// ---------------------------------------------------------------------------------------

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

fn assert_no_secret(haystack: &[u8], sink: &str) {
    for needle in [BIN_SECRET, BIN_SECRET_DECODED] {
        assert!(
            !haystack
                .windows(needle.len())
                .any(|window| window == needle.as_bytes()),
            "{sink} holds the secret form {needle:?}"
        );
    }
}

#[gpui::test]
async fn grpc_web_redaction_ac_bin_metadata_secret_reaches_no_sink(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let scratch = tempfile::tempdir().expect("the scratch directory opens");
    let store_dir = scratch.path().join("local-store");
    std::fs::create_dir_all(&store_dir).expect("the store folder is created");
    let store = {
        let mut store =
            LocalStore::open(store_dir.join("pustman.db")).expect("the local store opens");
        store.migrate().expect("the schema migrates");
        Arc::new(Mutex::new(store))
    };
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, cx) = boot(cx, &store, Arc::clone(&keychain));
    let server = start_web_server(cx);
    let folder = fixture(
        &format!("http://{}", server.address),
        vec![KeyValue {
            key: "x-auth-bin".to_string(),
            value: Some("{{token}}".to_string()),
            description: None,
            enabled: true,
            extra: BTreeMap::new(),
        }],
    );
    keychain
        .set(&folder.secret_key(), &SecretValue::new(BIN_SECRET))
        .expect("the fixture secret stores");

    let editor = reopen_and_invoke(cx, &workspace, &folder, &server).await;
    let status = cx.read(|cx| {
        editor
            .read(cx)
            .last_response()
            .map(|response| response.status.code)
    });
    assert_eq!(
        status,
        Some(0),
        "the secret resolved and the call answered OK"
    );

    // Let debounced saves (open tabs, history) reach the store before scanning it.
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();

    let entries: Vec<ConsoleEntry> = cx.read(|cx| {
        cx.global::<ConsoleStore>()
            .entries()
            .iter()
            .cloned()
            .collect()
    });
    assert!(
        entries.iter().any(|entry| entry.protocol == "grpc"),
        "the call lands a gRPC Console entry: {:?}",
        entries
            .iter()
            .map(|entry| &entry.protocol)
            .collect::<Vec<_>>()
    );
    // No caller secrets: the entries themselves must already be redacted.
    let exported = export_text(&entries, &SecretValues::new());
    assert!(!exported.is_empty(), "the export renders the entries");
    assert_no_secret(exported.as_bytes(), "the Console export");

    let mut files = Vec::new();
    collect_files(&store_dir, &mut files);
    collect_files(&folder.root, &mut files);
    assert!(
        files.iter().any(|(path, _)| path.starts_with(&store_dir)),
        "the local store wrote a file"
    );
    for (path, bytes) in &files {
        assert_no_secret(bytes, &format!("the file {}", path.display()));
    }
}
