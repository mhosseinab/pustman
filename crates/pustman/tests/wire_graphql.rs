//! The GraphQL wire: in the app as `pustman::init_with_store` builds it,
//! `workspace::NewGraphQlRequest` opens a GraphQL tab whose Send goes through the app's
//! real `ReqwestTransport` to a loopback server, and a 200 response carrying `errors[]`
//! shows the errors panel (REQ-GQL-01, REQ-GQL-05) and lands one Console entry named
//! `graphql`.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use console::ConsoleStore;
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use pustman::StoreLocation;
use pustman_actions::request::Send;
use pustman_actions::workspace::NewGraphQlRequest;
use request_editor::graphql_editor::GraphQlEditor;
use response_viewer::graphql_errors::{GRAPHQL_ERROR_MESSAGE_SELECTORS, GRAPHQL_ERRORS_SELECTOR};
use ui::test_support::draw_window;
use workspace::Workspace;

/// Two operations, so the picker's default (the first) goes out as `operationName`.
const QUERY: &str =
    "query Users($limit: Int) { users(limit: $limit) { id } }\nquery Other { other }";
const VARIABLES: &str = r#"{"limit": 2}"#;

/// A GraphQL server's partial failure: HTTP 200 with `errors[]` next to `data`.
const ERRORS_REPLY: &str = r#"{"data":{"users":null},"errors":[{"message":"Not authorised to list users","path":["users"],"locations":[{"line":1,"column":29}]}]}"#;

/// How long the send may take to come back over the loopback socket.
const SEND_WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

/// One request the loopback server received: its method and raw body.
#[derive(Clone, Debug)]
struct Received {
    method: String,
    body: Vec<u8>,
}

/// A loopback HTTP server on the app's tokio runtime that records every request and
/// answers each with [`ERRORS_REPLY`].
struct ErrorsServer {
    url: String,
    received: Arc<Mutex<Vec<Received>>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl ErrorsServer {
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
                        async move { answer(request, records).await }
                    });
                    if http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await
                        .is_err()
                    {
                        // A client that hangs up mid-request is not the test's failure;
                        // the assertions on what arrived catch a send that never landed.
                    }
                });
            }
        });
        Self {
            url: format!("http://{address}/graphql"),
            received,
            accept_task,
        }
    }

    fn received(&self) -> Vec<Received> {
        self.received
            .lock()
            .expect("the server's record lock is free")
            .clone()
    }
}

impl Drop for ErrorsServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn answer(
    request: Request<Incoming>,
    records: Arc<Mutex<Vec<Received>>>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let method = request.method().to_string();
    let body = match request.into_body().collect().await {
        Ok(collected) => collected.to_bytes().to_vec(),
        Err(_read_error) => Vec::new(),
    };
    records
        .lock()
        .expect("the server's record lock is free")
        .push(Received { method, body });
    let response = Response::builder()
        .status(200)
        .header("Content-Type", "application/json")
        .body(Full::new(Bytes::from_static(ERRORS_REPLY.as_bytes())))
        .expect("a static response builds");
    Ok(response)
}

/// The app's one window on the full init order over the in-memory store, drawn and
/// active (the `wire_request_editor.rs` shape).
fn boot_app(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::InMemory));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| pustman::StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);
    (workspace, cx)
}

fn active_graphql_editor(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<GraphQlEditor>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .active_item()
            .and_then(|item| item.to_any_view().downcast::<GraphQlEditor>().ok())
    })
}

/// Focus `area` the way a click into it would, then type `text` into it.
fn type_into(
    cx: &mut VisualTestContext,
    area: impl Fn(&GraphQlEditor) -> &Entity<text_input::TextArea>,
    editor: &Entity<GraphQlEditor>,
    text: &str,
) {
    cx.update(|window, cx| {
        let handle = area(editor.read(cx)).read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    draw_window(cx);
    cx.simulate_input(text);
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
async fn wire_graphql_new_request_sends_and_shows_errors(cx: &mut TestAppContext) {
    // The send crosses a real socket on the app's tokio runtime: the scheduler may park
    // for its wake-ups (the `gpui-testing` skill's real-IO mode).
    cx.executor().allow_parking();
    let (workspace, cx) = boot_app(cx);
    let server = ErrorsServer::start(cx);

    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    draw_window(cx);
    let editor = active_graphql_editor(&workspace, cx)
        .expect("NewGraphQlRequest opens a GraphQL tab in the center pane (REQ-GQL-01)");

    // The new tab puts the cursor in its URL field.
    cx.simulate_input(&server.url);
    cx.run_until_parked();
    type_into(cx, GraphQlEditor::query_input, &editor, QUERY);
    editor.update(cx, |editor, cx| editor.set_variables_open(true, cx));
    draw_window(cx);
    type_into(cx, GraphQlEditor::variables_input, &editor, VARIABLES);
    assert!(
        cx.read(|cx| editor.read(cx).variables_error().is_none()),
        "the typed variables are valid JSON"
    );

    cx.dispatch_action(Send);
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
            waited < SEND_WAIT,
            "the GraphQL send never came back from the loopback server"
        );
        cx.executor().timer(POLL).await;
        waited += POLL;
    }
    // The errors parse runs on a background task after the response lands.
    cx.run_until_parked();
    draw_window(cx);

    let received = server.received();
    assert_eq!(received.len(), 1, "Send reaches the server exactly once");
    assert_eq!(received[0].method, "POST", "GraphQL goes out as a POST");
    let body: serde_json::Value =
        serde_json::from_slice(&received[0].body).expect("the GraphQL body is JSON");
    assert_eq!(
        body,
        serde_json::json!({
            "query": QUERY,
            "variables": {"limit": 2},
            "operationName": "Users",
        }),
        "the server receives the typed query, the parsed variables and the picked operation"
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
    assert!(
        cx.debug_bounds(GRAPHQL_ERRORS_SELECTOR).is_some(),
        "a 200 GraphQL reply carrying errors[] shows the errors panel (REQ-GQL-05)"
    );
    assert!(
        cx.debug_bounds(GRAPHQL_ERROR_MESSAGE_SELECTORS[0])
            .is_some(),
        "the panel lists the server's error message"
    );

    let protocols: Vec<String> = cx.read(|cx| {
        cx.global::<ConsoleStore>()
            .entries()
            .iter()
            .map(|entry| entry.protocol.clone())
            .collect()
    });
    assert_eq!(
        protocols,
        vec![String::from("graphql")],
        "the send lands one Console entry named graphql"
    );
}
