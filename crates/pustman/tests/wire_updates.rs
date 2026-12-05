//! The updates wire: in the app as `pustman::init_with_store` builds it, the
//! release check and the help-wanted count go through a real `ReqwestTransport` to a
//! local fake GitHub on 127.0.0.1. One session is offered a release: 30 s in, the
//! status-bar pill appears, the contribute card stays hidden beside it, and Skip hides
//! the pill. A second session, up to date after seven days of use, shows the Welcome
//! view's contribute card with the fake GitHub's help-wanted count.
//!
//! The base URL is overridden here only, by the test's own transport: the product code
//! keeps `api.github.com` hard-coded, and this transport refuses any other host, so the
//! test never reaches the real GitHub.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures_like::BoxFuture;
use gpui::{Entity, TestAppContext, VisualTestContext};
use http_body_util::Full;
use http_engine::{ReqwestTransport, ResolvedRequest, Response as HttpResponse, Transport};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use pustman::{AppStore, StoreLocation};
use ui::test_support::{draw_window, press_key};
use updates::contribute::{
    CONTRIBUTE_CARD_SELECTOR, CONTRIBUTE_COUNT_SELECTOR, ContributeState, save_contribute_state,
};
use updates::update_pill::UPDATE_PILL_SELECTOR;
use updates::update_scheduler::FIRST_CHECK_DELAY;
use updates::{ContributeCard, UpdateChecker};
use workspace::{WelcomeCard, Workspace};

/// `futures::future::BoxFuture` under the name the transport trait returns, without a
/// direct `futures` dependency.
mod futures_like {
    pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
}

const NEWER_RELEASE: &str = r#"[{"tag_name":"v99.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/mhosseinab/pustman/releases/tag/v99.0.0","body":"Notes for v99.0.0","published_at":"2026-12-01T00:00:00Z"}]"#;
const NO_RELEASES: &str = "[]";
const HELP_WANTED: &str = r#"{"total_count":12,"incomplete_results":false,"items":[]}"#;

const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// A fake `api.github.com` on the app's tokio runtime: releases answer with `releases`,
/// the issue search with [`HELP_WANTED`]; every path is recorded.
struct FakeGithub {
    address: SocketAddr,
    paths: Arc<Mutex<Vec<String>>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl FakeGithub {
    fn start(cx: &TestAppContext, releases: &'static str) -> Self {
        let handle = cx.read(gpui_tokio::Tokio::handle);
        let listener = handle
            .block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))
            .expect("the loopback listener binds");
        let address = listener.local_addr().expect("the bound address");
        let paths = Arc::new(Mutex::new(Vec::new()));
        let records = paths.clone();
        let accept_task = handle.spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    continue;
                };
                let records = records.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |request: Request<Incoming>| {
                        let records = records.clone();
                        async move { answer(request, releases, records) }
                    });
                    if http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await
                        .is_err()
                    {
                        // A client hanging up is not the test's failure; the assertions
                        // on what the app shows catch a check that never landed.
                    }
                });
            }
        });
        Self {
            address,
            paths,
            accept_task,
        }
    }

    fn paths(&self) -> Vec<String> {
        self.paths.lock().expect("the path lock is free").clone()
    }
}

impl Drop for FakeGithub {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

fn answer(
    request: Request<Incoming>,
    releases: &'static str,
    records: Arc<Mutex<Vec<String>>>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = request.uri().path().to_string();
    records
        .lock()
        .expect("the path lock is free")
        .push(path.clone());
    let body = if path.starts_with("/search/issues") {
        HELP_WANTED
    } else if path == "/repos/mhosseinab/pustman/releases" {
        releases
    } else {
        "{}"
    };
    let response = Response::builder()
        .status(200)
        .header("Content-Type", "application/json")
        .body(Full::new(Bytes::from_static(body.as_bytes())))
        .expect("a static response builds");
    Ok(response)
}

/// The app's real transport, pointed at [`FakeGithub`]: an `api.github.com` URL is
/// rewritten to the loopback server, anything else is a test failure.
struct LoopbackGithub {
    inner: ReqwestTransport,
    address: SocketAddr,
}

impl Transport for LoopbackGithub {
    fn send(
        &self,
        mut request: ResolvedRequest,
    ) -> BoxFuture<'static, Result<HttpResponse, http_engine::TransportError>> {
        assert_eq!(
            request.url.host_str(),
            Some("api.github.com"),
            "the app only ever asks GitHub's API"
        );
        let rewritten = request.url.set_scheme("http").is_ok()
            && request.url.set_ip_host(self.address.ip()).is_ok()
            && request.url.set_port(Some(self.address.port())).is_ok();
        assert!(rewritten, "the GitHub URL points at the loopback server");
        self.inner.send(request)
    }
}

fn today() -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is past 1970")
        .as_secs();
    i64::try_from(now).expect("seconds fit i64") / SECONDS_PER_DAY
}

/// One app session with its fake GitHub answering `releases`: the full init order over an in-memory store that has seen seven
/// days of use, the update checker on [`LoopbackGithub`], and the workspace window.
fn boot_session<'a>(
    cx: &'a mut TestAppContext,
    releases: &'static str,
    settings_file: PathBuf,
) -> (Entity<UpdateChecker>, FakeGithub, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::InMemory));
    cx.run_until_parked();
    let github = FakeGithub::start(cx, releases);
    let store = cx.read(|cx| Arc::clone(&cx.global::<AppStore>().0));
    {
        let store = store.lock().expect("the store is free");
        let seeded = ContributeState {
            days_used: 7,
            last_day: Some(today()),
            ..ContributeState::default()
        };
        save_contribute_state(&store, &seeded).expect("the use days are stored");
    }
    let address = github.address;
    let checker = cx.update(|cx| {
        let transport = LoopbackGithub {
            inner: ReqwestTransport::new(gpui_tokio::Tokio::handle(cx)),
            address,
        };
        let checker = updates::init(Arc::new(transport), settings_file, cx);
        checker.update(cx, |checker, cx| checker.attach_store(store, cx));
        checker
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| pustman::StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    draw_window(cx);
    (checker, github, cx)
}

/// Run past the first check's delay, then wait (on GPUI timers) until `done` holds.
async fn wait_for(
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let mut waited = Duration::ZERO;
    loop {
        cx.run_until_parked();
        draw_window(cx);
        if done(cx) {
            return;
        }
        assert!(waited < WAIT, "timed out waiting for {what}");
        cx.executor().timer(POLL).await;
        waited += POLL;
    }
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    draw_window(cx);
    cx.debug_bounds(selector).is_some()
}

fn welcome_card(cx: &mut VisualTestContext) -> Entity<ContributeCard> {
    cx.read(|cx| {
        cx.try_global::<WelcomeCard>()
            .and_then(|slot| slot.0.clone().downcast::<ContributeCard>().ok())
            .expect("the Welcome view's slot holds the contribute card")
    })
}

#[gpui::test]
async fn wire_updates_pill_then_skip_and_contribute_card_with_count(
    offered: &mut TestAppContext,
    up_to_date: &mut TestAppContext,
) {
    // Both checks cross a real socket on the app's tokio runtime (real-IO mode).
    offered.executor().allow_parking();
    up_to_date.executor().allow_parking();
    let dir = tempfile::tempdir().expect("a temp dir");

    // Session 1: GitHub offers v99.0.0.
    let (checker, github, cx) =
        boot_session(offered, NEWER_RELEASE, dir.path().join("offered.json"));
    assert!(
        !drawn(cx, UPDATE_PILL_SELECTOR),
        "no pill before the first check"
    );
    cx.executor()
        .advance_clock(FIRST_CHECK_DELAY + Duration::from_secs(1));
    wait_for(cx, "the update pill", |cx| drawn(cx, UPDATE_PILL_SELECTOR)).await;
    assert!(
        github
            .paths()
            .contains(&"/repos/mhosseinab/pustman/releases".to_string()),
        "the check went to the fake GitHub's releases endpoint"
    );
    assert!(
        !drawn(cx, CONTRIBUTE_CARD_SELECTOR),
        "the contribute card never shows in a session that offers an update"
    );

    let pill = cx
        .debug_bounds(UPDATE_PILL_SELECTOR)
        .expect("the pill is drawn");
    cx.simulate_click(pill.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        drawn(cx, updates::update_pill::RELEASE_POPOVER_SELECTOR),
        "clicking the pill opens the release popover"
    );
    // The popover opens on Download; Skip is the tab stop before it.
    // Key handlers register when the focused frame paints, so draw between keys.
    press_key(cx, "shift-tab");
    cx.run_until_parked();
    draw_window(cx);
    press_key(cx, "enter");
    wait_for(cx, "the pill to hide after Skip", |cx| {
        !drawn(cx, UPDATE_PILL_SELECTOR)
    })
    .await;
    assert!(
        cx.read(|cx| checker.read(cx).available().is_none()),
        "Skip stops offering the release"
    );
    let saved = std::fs::read_to_string(dir.path().join("offered.json"))
        .expect("Skip writes the user settings file");
    assert!(
        saved.contains(r#""skipped_version": "99.0.0""#),
        "the skip is saved: {saved}"
    );
    assert!(
        !drawn(cx, CONTRIBUTE_CARD_SELECTOR),
        "the card stays hidden for the rest of a session that offered an update"
    );

    // Session 2: up to date, seven days of use — the Welcome view shows the card.
    let (_checker, github, cx) =
        boot_session(up_to_date, NO_RELEASES, dir.path().join("current.json"));
    assert!(
        !drawn(cx, CONTRIBUTE_CARD_SELECTOR),
        "the card waits for the update state to settle"
    );
    cx.executor()
        .advance_clock(FIRST_CHECK_DELAY + Duration::from_secs(1));
    wait_for(cx, "the contribute card and its count", |cx| {
        drawn(cx, CONTRIBUTE_CARD_SELECTOR) && drawn(cx, CONTRIBUTE_COUNT_SELECTOR)
    })
    .await;
    assert!(!drawn(cx, UPDATE_PILL_SELECTOR), "no pill when up to date");
    let card = welcome_card(cx);
    assert_eq!(
        cx.read(|cx| card.read(cx).count_line()),
        Some("12 issues tagged help wanted".to_string()),
        "the card shows the fake GitHub's help-wanted count"
    );
    assert!(
        github.paths().iter().any(|path| path == "/search/issues"),
        "the count came from the fake GitHub's issue search"
    );
}
