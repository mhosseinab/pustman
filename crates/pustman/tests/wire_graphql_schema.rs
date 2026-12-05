//! The GraphQL schema wire: in the app as `pustman::init_with_store` builds it, a
//! GraphQL tab fetches its schema by introspection through the app's real transport from
//! a loopback server, offers the schema's fields as completions, and lists a validation
//! error for a field the schema does not have.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::convert::Infallible;
use std::time::Duration;

use bytes::Bytes;
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use pustman::StoreLocation;
use pustman_actions::graphql::FetchSchema;
use pustman_actions::workspace::NewGraphQlRequest;
use request_editor::graphql_diagnostics::QUERY_DIAGNOSTICS_SELECTOR;
use request_editor::graphql_editor::GraphQlEditor;
use ui::test_support::draw_window;
use workspace::Workspace;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");

/// How long a loopback round trip or the debounced validation may take.
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

/// A loopback server on the app's tokio runtime answering every request with the
/// fixture introspection result.
struct IntrospectionServer {
    url: String,
    accept_task: tokio::task::JoinHandle<()>,
}

impl IntrospectionServer {
    fn start(cx: &VisualTestContext) -> Self {
        let handle = cx.read(gpui_tokio::Tokio::handle);
        let listener = handle
            .block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))
            .expect("the loopback listener binds");
        let address = listener.local_addr().expect("the bound address");
        let accept_task = handle.spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    continue;
                };
                tokio::spawn(async move {
                    if http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service_fn(answer))
                        .await
                        .is_err()
                    {
                        // A client hanging up is not the test's failure; the schema
                        // assertions catch a fetch that never landed.
                    }
                });
            }
        });
        Self {
            url: format!("http://{address}/graphql"),
            accept_task,
        }
    }
}

impl Drop for IntrospectionServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn answer(request: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    // Drain the introspection query before replying so the connection stays well-formed.
    if request.into_body().collect().await.is_err() {
        // The reply does not depend on the body.
    }
    let response = Response::builder()
        .status(200)
        .header("Content-Type", "application/json")
        .body(Full::new(Bytes::from_static(COUNTRIES.as_bytes())))
        .expect("a static response builds");
    Ok(response)
}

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

/// Run the app until `done` holds, failing with `what` after [`WAIT`].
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

// The Verify filter selects by test path, so the module carries the file's name.
mod wire_graphql_schema {
    use super::*;

    #[gpui::test]
    async fn wire_graphql_fetch_schema_complete_and_validate(cx: &mut TestAppContext) {
        // The fetch crosses a real socket on the app's tokio runtime (real-IO mode).
        cx.executor().allow_parking();
        let (workspace, cx) = boot_app(cx);
        let server = IntrospectionServer::start(cx);

        cx.dispatch_action(NewGraphQlRequest);
        cx.run_until_parked();
        draw_window(cx);
        let editor = active_graphql_editor(&workspace, cx)
            .expect("NewGraphQlRequest opens a GraphQL tab in the center pane");
        cx.simulate_input(&server.url);
        cx.run_until_parked();

        cx.dispatch_action(FetchSchema);
        wait_until(
            cx,
            "the schema never came back from the loopback server",
            |cx| {
                cx.read(|cx| {
                    let editor = editor.read(cx);
                    !editor.is_fetching_schema() && editor.schema().is_some()
                })
            },
        )
        .await;

        cx.update(|window, cx| {
            let handle = editor.read(cx).query_input().read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        draw_window(cx);
        cx.simulate_input("{ c");
        cx.run_until_parked();
        let matches = cx.read(|cx| {
            editor
                .read(cx)
                .query_completion()
                .read(cx)
                .matches()
                .to_vec()
        });
        assert!(
            matches.iter().any(|item| item == "countries"),
            "the fetched schema's Query fields are offered: {matches:?}"
        );
        cx.simulate_keystrokes("escape");
        cx.simulate_input("ountries { code nope } }");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();

        wait_until(cx, "the unknown field was never reported", |cx| {
            cx.read(|cx| !editor.read(cx).query_diagnostics().is_empty())
        })
        .await;
        let labels: Vec<String> = cx.read(|cx| {
            editor
                .read(cx)
                .query_diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.label())
                .collect()
        });
        assert_eq!(
            labels,
            vec![String::from(
                "Line 1, col 20 — Cannot query field \"nope\" on type \"Country\"."
            )],
            "the unknown field is listed with its line and column"
        );
        assert!(
            cx.debug_bounds(QUERY_DIAGNOSTICS_SELECTOR).is_some(),
            "the error rows show under the Query editor"
        );
    }
}
