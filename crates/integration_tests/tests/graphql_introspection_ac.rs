//! GraphQL introspection AC (REQ-GQL-02): through the app as `pustman::init_with_store`
//! builds it, a GraphQL tab fetches its schema on demand from a loopback server; the
//! schema is cached per URL in the local store, so a relaunch on the same store shows it
//! with zero requests to the server; a server with introspection disabled produces the
//! server's own message in the editor; and a Bearer secret used for the fetch reaches
//! none of the workspace files, the SQLite database or the Console export.
//!
//! Fixture values are obviously fake (`.agents/rules/tests.md`).

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, GraphQlRequest, ItemId, SecretValues};
use bytes::Bytes;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use pustman::{StartupProblems, StoreLocation};
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::graphql_schema_bar::SchemaStatus;
use storage::LocalStore;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");
/// What a server with introspection disabled answers (the shape Apollo and others use).
const DISABLED: &str =
    r#"{"errors":[{"message":"GraphQL introspection is not allowed by this fake server"}]}"#;
const DISABLED_MESSAGE: &str = "GraphQL introspection is not allowed by this fake server";
/// The Bearer token the fetch carries. Obviously fake.
const BEARER: &str = "token-REDACTED-example-s76";

const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

/// A loopback server on the app's tokio runtime answering every request with `body`,
/// counting the requests and keeping the last `Authorization` header it saw.
struct GraphQlServer {
    url: String,
    requests: Arc<AtomicUsize>,
    authorization: Arc<Mutex<Option<String>>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl GraphQlServer {
    fn start(cx: &VisualTestContext, body: &'static str) -> Self {
        let handle = cx.read(gpui_tokio::Tokio::handle);
        let listener = handle
            .block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))
            .expect("the loopback listener binds");
        let address = listener.local_addr().expect("the bound address");
        let requests = Arc::new(AtomicUsize::new(0));
        let authorization = Arc::new(Mutex::new(None));
        let accept_task = handle.spawn({
            let requests = Arc::clone(&requests);
            let authorization = Arc::clone(&authorization);
            async move {
                loop {
                    let Ok((stream, _peer)) = listener.accept().await else {
                        continue;
                    };
                    let requests = Arc::clone(&requests);
                    let authorization = Arc::clone(&authorization);
                    tokio::spawn(async move {
                        let service = service_fn(move |request| {
                            answer(
                                request,
                                body,
                                Arc::clone(&requests),
                                Arc::clone(&authorization),
                            )
                        });
                        if http1::Builder::new()
                            .serve_connection(TokioIo::new(stream), service)
                            .await
                            .is_err()
                        {
                            // A client hanging up is not the test's failure; the
                            // schema assertions catch a fetch that never landed.
                        }
                    });
                }
            }
        });
        Self {
            url: format!("http://{address}/graphql"),
            requests,
            authorization,
            accept_task,
        }
    }

    fn request_count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

impl Drop for GraphQlServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn answer(
    request: Request<Incoming>,
    body: &'static str,
    requests: Arc<AtomicUsize>,
    authorization: Arc<Mutex<Option<String>>>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    requests.fetch_add(1, Ordering::SeqCst);
    let seen = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    *authorization.lock().expect("the header slot") = seen;
    if request.into_body().collect().await.is_err() {
        // The reply does not depend on the body.
    }
    let response = Response::builder()
        .status(200)
        .header("Content-Type", "application/json")
        .body(Full::new(Bytes::from_static(body.as_bytes())))
        .expect("a static response builds");
    Ok(response)
}

/// A store on disk, so the SQLite file's bytes can be scanned.
fn file_store(path: &Path) -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open(path).expect("the store file opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

fn boot<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(store))));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);
    (workspace, cx)
}

fn graphql_request(url: &str, auth: Auth) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: url.to_owned(),
        headers: Vec::new(),
        auth,
        query: String::from("{ countries { code } }"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

/// Open `request` as a tab in `workspace`'s center pane.
fn open_tab(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    request: GraphQlRequest,
) -> Entity<GraphQlEditor> {
    let editor = cx.update(|window, cx| cx.new(|cx| GraphQlEditor::new(request, window, cx)));
    cx.update(|_window, cx| {
        let pane = workspace.read(cx).center_pane().clone();
        pane.update(cx, |pane, cx| pane.add_item(editor.clone(), cx));
    });
    cx.run_until_parked();
    draw_window(cx);
    editor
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
            break;
        }
        assert!(waited < WAIT, "{what}");
        cx.executor().timer(POLL).await;
        waited += POLL;
    }
    draw_window(cx);
}

async fn fetch_schema(cx: &mut VisualTestContext, editor: &Entity<GraphQlEditor>) {
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.fetch_schema(window, cx)));
    wait_until(cx, "the schema fetch never finished", |cx| {
        cx.read(|cx| !editor.read(cx).is_fetching_schema())
    })
    .await;
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).expect("the directory lists") {
            let path = entry.expect("the entry reads").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

// The Verify filters select by test path, so each module carries its AC's name.
mod graphql_introspection_ac {
    use super::*;

    #[gpui::test]
    async fn test_fetched_schema_is_back_after_a_relaunch_without_asking_the_server(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let scratch = tempfile::tempdir().expect("the scratch directory opens");
        let store = file_store(&scratch.path().join("pustman.db"));
        let (workspace, cx) = boot(cx, &store);
        let server = GraphQlServer::start(cx, COUNTRIES);

        let editor = open_tab(cx, &workspace, graphql_request(&server.url, Auth::None));
        assert!(
            cx.read(|cx| editor.read(cx).schema().is_none()),
            "no schema before it is asked for"
        );
        assert_eq!(server.request_count(), 0, "opening a tab fetches nothing");
        fetch_schema(cx, &editor).await;
        assert!(
            cx.read(|cx| editor.read(cx).schema().is_some()),
            "the fetch loads the schema"
        );
        assert_eq!(server.request_count(), 1, "one fetch, one request");

        cx.update(|_window, cx| {
            pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(&store)))
        });
        let (relaunched, cx) = cx.add_window_view(Workspace::new);
        cx.run_until_parked();
        let reopened = open_tab(cx, &relaunched, graphql_request(&server.url, Auth::None));
        wait_until(cx, "the cached schema never loaded", |cx| {
            cx.read(|cx| reopened.read(cx).schema().is_some())
        })
        .await;
        let status = cx.read(|cx| reopened.read(cx).schema_status().clone());
        assert!(
            matches!(status, SchemaStatus::Loaded { type_count, .. } if type_count > 0),
            "the relaunched tab shows the cached schema: {status:?}"
        );
        assert_eq!(
            server.request_count(),
            1,
            "the cached schema loads with zero requests to the server"
        );
    }
}

mod graphql_introspection_disabled_ac {
    use super::*;

    #[gpui::test]
    async fn test_disabled_introspection_shows_the_servers_message(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let scratch = tempfile::tempdir().expect("the scratch directory opens");
        let store = file_store(&scratch.path().join("pustman.db"));
        let (workspace, cx) = boot(cx, &store);
        let server = GraphQlServer::start(cx, DISABLED);

        let editor = open_tab(cx, &workspace, graphql_request(&server.url, Auth::None));
        fetch_schema(cx, &editor).await;

        let status = cx.read(|cx| editor.read(cx).schema_status().clone());
        let SchemaStatus::Failed(message) = status else {
            panic!("a refused introspection is a failure: {status:?}");
        };
        assert!(
            message.contains(DISABLED_MESSAGE),
            "the editor shows the server's message: {message}"
        );
        assert!(
            cx.read(|cx| editor.read(cx).schema().is_none()),
            "no schema is loaded from an errors array"
        );
    }
}

mod graphql_introspection_redaction_ac {
    use super::*;

    #[gpui::test]
    async fn test_bearer_secret_of_the_fetch_reaches_no_file_database_or_console_export(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let scratch = tempfile::tempdir().expect("the scratch directory opens");
        let root = scratch.path().join("workspace");
        std::fs::create_dir_all(&root).expect("the workspace folder is created");
        let document = serde_json::json!({
            "id": ItemId::new().to_string(),
            "name": "GraphQL workspace",
            "format_version": "1.0",
        });
        std::fs::write(
            root.join("pustman.json"),
            serde_json::to_string_pretty(&document).expect("the fixture serializes"),
        )
        .expect("the workspace document is written");
        let database = scratch.path().join("pustman.db");
        let store = file_store(&database);
        let (workspace, cx) = boot(cx, &store);
        let opener = cx
            .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
            .expect("the window has open-workspace state");
        cx.update(|_, cx| opener.update(cx, |opener, cx| opener.open_folder(root.clone(), cx)));
        cx.run_until_parked();
        let server = GraphQlServer::start(cx, COUNTRIES);

        let auth = Auth::Bearer {
            token: Some(BEARER.to_owned()),
            extra: BTreeMap::new(),
        };
        let editor = open_tab(cx, &workspace, graphql_request(&server.url, auth));
        fetch_schema(cx, &editor).await;
        assert!(
            cx.read(|cx| editor.read(cx).schema().is_some()),
            "the authorised fetch loads the schema"
        );
        assert_eq!(
            server
                .authorization
                .lock()
                .expect("the header slot")
                .clone(),
            Some(format!("Bearer {BEARER}")),
            "the fetch carried the Bearer secret"
        );
        // The schema fetch itself records no Console entry; a send under the same
        // Bearer does, so the export below is never vacuously clean.
        cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
        wait_until(cx, "the send never finished", |cx| {
            cx.read(|cx| !editor.read(cx).is_sending())
        })
        .await;
        assert_eq!(server.request_count(), 2, "the fetch and the send");

        let export = cx.read(|cx| {
            let entries: Vec<_> = cx
                .try_global::<console::ConsoleStore>()
                .map(|store| store.entries().iter().cloned().collect())
                .unwrap_or_default();
            assert!(!entries.is_empty(), "the send is in the Console");
            console::export_text(&entries, &SecretValues::new())
        });
        assert!(
            !export.contains(BEARER),
            "the Console export holds no secret:\n{export}"
        );

        // Flush the store so the database file (and its journal) hold every write.
        drop(store);
        for path in files_under(scratch.path()) {
            let bytes = std::fs::read(&path).expect("the file reads");
            assert!(
                !contains(&bytes, BEARER),
                "the secret leaked into {}",
                path.display()
            );
        }
        assert!(database.exists(), "the SQLite database was scanned");
    }
}
