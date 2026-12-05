//! The OpenAPI import wire: in the app as `pustman::init_with_store` builds it,
//! `import_export::Import` on a petstore 3.1 YAML file — answered through the test
//! platform's path prompt, so no native file dialog — routes through
//! `import_environment`'s `route_work` to the collection importer. The
//! Collections tree then shows the API's tag folders and operation names, and sending
//! one imported request resolves `{{baseUrl}}` to a loopback server.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::ItemId;
use bytes::Bytes;
use collections_panel::{CollectionsTree, TreeRow};
use gpui::{Entity, TestAppContext, VisualTestContext};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use pustman::{StartupProblems, StoreLocation};
use pustman_actions::import_export::Import;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use request_editor::RequestEditor;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};

/// The petstore fixture the OpenAPI parser's own tests use.
const PETSTORE_31: &str = include_str!("../../api_model/tests/fixtures/openapi/petstore-3.1.yaml");

/// The fixture's first server — the one the importer turns into `{{baseUrl}}`.
const FIRST_SERVER: &str = "\"https://{region}.petstore.example/v1\"";

const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

/// A loopback HTTP server on the app's tokio runtime recording each request's
/// method and path-and-query, answering `200 []`.
struct LoopbackServer {
    base_url: String,
    received: Arc<Mutex<Vec<(String, String)>>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl LoopbackServer {
    fn start(cx: &VisualTestContext) -> Self {
        let handle = cx.read(gpui_tokio::Tokio::handle);
        let listener = handle
            .block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))
            .expect("the loopback listener binds");
        let address = listener.local_addr().expect("the bound address");
        let received = Arc::new(Mutex::new(Vec::new()));
        let records = received.clone();
        let accept_task = handle.spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    continue;
                };
                let records = records.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |request: Request<Incoming>| {
                        let records = records.clone();
                        async move { answer(request, records) }
                    });
                    if http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await
                        .is_err()
                    {
                        // A client hanging up is not the test's failure; the assertions
                        // on what arrived catch a send that never landed.
                    }
                });
            }
        });
        Self {
            base_url: format!("http://{address}/v1"),
            received,
            accept_task,
        }
    }

    fn received(&self) -> Vec<(String, String)> {
        self.received
            .lock()
            .expect("the server's record lock is free")
            .clone()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

fn answer(
    request: Request<Incoming>,
    records: Arc<Mutex<Vec<(String, String)>>>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let target = request
        .uri()
        .path_and_query()
        .map(ToString::to_string)
        .unwrap_or_default();
    records
        .lock()
        .expect("the server's record lock is free")
        .push((request.method().to_string(), target));
    let response = Response::builder()
        .status(200)
        .header("Content-Type", "application/json")
        .body(Full::new(Bytes::from_static(b"[]")))
        .expect("a static response builds");
    Ok(response)
}

/// An empty workspace folder plus, beside it, the petstore YAML whose first server
/// points at `base_url`.
struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    spec: PathBuf,
}

fn fixture(base_url: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).expect("the workspace dir is created");
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "OpenAPI workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    assert!(
        PETSTORE_31.contains(FIRST_SERVER),
        "the fixture's first server is the one this test redirects"
    );
    let spec_text = PETSTORE_31.replacen(FIRST_SERVER, &format!("\"{base_url}\""), 1);
    let spec = directory.path().join("petstore-3.1.yaml");
    std::fs::write(&spec, spec_text).expect("the spec is written");
    Fixture {
        _directory: directory,
        root,
        spec,
    }
}

fn boot(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::InMemory));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);
    (workspace, cx)
}

fn open_folder(cx: &mut VisualTestContext, workspace: &Entity<Workspace>, root: &Path) {
    let opener = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = root.to_path_buf();
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.open_folder(root, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn tree(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<CollectionsTree> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .left_dock()
            .read(cx)
            .panels()
            .iter()
            .find_map(|panel| panel.to_any_view().downcast::<CollectionsTree>().ok())
    })
    .expect("the window has the Collections panel")
}

fn rows(tree: &Entity<CollectionsTree>, cx: &VisualTestContext) -> Vec<TreeRow> {
    cx.read(|cx| tree.read(cx).rows().to_vec())
}

/// Expand every collapsed collection and folder until none is left.
fn expand_all(tree: &Entity<CollectionsTree>, cx: &mut VisualTestContext) {
    loop {
        let collapsed = rows(tree, cx).into_iter().find_map(|row| match row {
            TreeRow::Collection {
                id,
                is_expanded: false,
                ..
            }
            | TreeRow::Folder {
                id,
                is_expanded: false,
                ..
            } => Some(id),
            _ => None,
        });
        let Some(id) = collapsed else {
            break;
        };
        cx.update(|_, cx| tree.update(cx, |tree, cx| tree.set_expanded(id, true, cx)));
        cx.run_until_parked();
    }
    draw_window(cx);
}

fn active_editor(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<RequestEditor> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<RequestEditor>().ok())
        })
    })
    .expect("the active tab is a request editor")
}

#[gpui::test]
async fn wire_openapi_import_tree_and_send(cx: &mut TestAppContext) {
    // The import reads real files and the send crosses a real loopback socket: the
    // scheduler may park for their wake-ups (the `gpui-testing` skill's real-IO mode).
    cx.executor().allow_parking();
    let (workspace, cx) = boot(cx);
    let server = LoopbackServer::start(cx);
    let fixture = fixture(&server.base_url);
    open_folder(cx, &workspace, &fixture.root);
    let tree = tree(&workspace, cx);
    assert!(
        rows(&tree, cx).is_empty(),
        "the workspace starts with no collections"
    );

    // The app's Import, answered without the native dialog.
    cx.dispatch_action(Import);
    cx.run_until_parked();
    assert!(
        cx.did_prompt_for_paths(),
        "Import asks for the file to import"
    );
    let spec = fixture.spec.clone();
    cx.simulate_path_prompt_response(move |_| Some(vec![spec.clone()]));

    let mut waited = Duration::ZERO;
    loop {
        cx.run_until_parked();
        draw_window(cx);
        if rows(&tree, cx)
            .iter()
            .any(|row| matches!(row, TreeRow::Collection { .. }))
        {
            break;
        }
        assert!(
            waited < WAIT,
            "the imported collection never appeared in the tree"
        );
        cx.executor().timer(POLL).await;
        waited += POLL;
    }
    expand_all(&tree, cx);

    let rows = rows(&tree, cx);
    let names: Vec<&str> = rows.iter().map(TreeRow::name).collect();
    assert!(
        rows.iter().any(
            |row| matches!(row, TreeRow::Collection { name, .. } if name == "Swagger Petstore")
        ),
        "the collection is named after the API's title; rows: {names:?}"
    );
    for tag in ["pets", "store"] {
        assert!(
            rows.iter()
                .any(|row| matches!(row, TreeRow::Folder { name, .. } if name == tag)),
            "the tag {tag:?} is a folder; rows: {names:?}"
        );
    }
    for (operation, method) in [
        ("List all pets", "GET"),
        ("Info for a specific pet", "GET"),
        ("Find an order", "GET"),
        ("Health check", "GET"),
    ] {
        assert!(
            rows.iter()
                .any(|row| row.name() == operation && row.method() == Some(method)),
            "the operation {operation:?} is a {method} request row; rows: {names:?}"
        );
    }

    // Open the imported "List all pets" the way a user does, and send it.
    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input("List all pets");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_editor(&workspace, cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().url.clone()),
        "{{baseUrl}}/pets",
        "the imported request keeps {{{{baseUrl}}}} in its URL"
    );

    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    let mut waited = Duration::ZERO;
    loop {
        cx.run_until_parked();
        let landed = cx.read(|cx| {
            let editor = editor.read(cx);
            !editor.is_sending() && editor.response_view().read(cx).response().is_some()
        });
        if landed {
            break;
        }
        assert!(
            waited < WAIT,
            "the send never came back from the loopback server"
        );
        cx.executor().timer(POLL).await;
        waited += POLL;
    }

    let received = server.received();
    assert_eq!(received.len(), 1, "Send reaches the server exactly once");
    let (method, target) = &received[0];
    assert_eq!(method, "GET");
    assert!(
        target.starts_with("/v1/pets"),
        "{{{{baseUrl}}}} resolved to the loopback server's /v1 base; got {target:?}"
    );
    let status = cx.read(|cx| {
        editor
            .read(cx)
            .response_view()
            .read(cx)
            .response()
            .map(|response| response.status)
    });
    assert_eq!(status, Some(200), "the response viewer shows the 200 reply");
}
