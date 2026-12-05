//! The app's network settings reach real sends (REQ-HTTP-10/11). A manual proxy in
//! the settings JSON, with its credentials in the keychain, carries a send made through
//! the production path (the settings store → `pustman::wire_network_settings` →
//! `HttpClient::send_request` over `ReqwestTransport`) to an
//! in-process loopback proxy; the Console names that proxy and never its password; the
//! per-request "Bypass proxy" toggle sends direct; a settings change applies to the next
//! send; and a missing keychain entry fails the send naming the entry, never a value.
//!
//! The proxy is a copy of the loopback forward proxy (`http_engine`'s `proxy_tests.rs`
//! keeps its own private): it records the request line and `Proxy-Authorization` and
//! answers `200 proxied` itself, never contacting the upstream. Target hosts are `.test`
//! names — loopback hosts always go direct, so they could not prove the route.
//!
//! Fixture values are obviously fake (`.agents/rules/tests.md`).

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helper fns below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{Auth, Body, HttpRequest, ItemId, Method, RequestSettings, SecretRef};
use base64::Engine;
use console::{ConsoleStore, record_outcome};
use gpui::{AppContext, Entity, Subscription, TestAppContext};
use http_engine::proxy::network_secret_key;
use http_engine::{HttpClient, PipelineError, ReqwestTransport, SendInput, TransportError};
use secrets::{MemorySecretStore, SecretStore, SecretValue};
use settings::SettingsStore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use variables::ScopeStack;

/// The keychain entry the settings name for the proxy's credentials.
const PROXY_SECRET: &str = "corp-proxy";
/// The proxy's user name and password as the keychain holds them (`username:password`).
const PROXY_USER: &str = "proxy-user";
const PROXY_PASSWORD: &str = "fake-proxy-pass-REDACTED-example";

/// One request line and `Proxy-Authorization` header the proxy received.
#[derive(Clone, Debug)]
struct Seen {
    target: String,
    proxy_authorization: Option<String>,
}

/// A loopback HTTP forward proxy: records every request and answers `200 proxied`.
struct HttpProxy {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl HttpProxy {
    fn start(runtime: &tokio::runtime::Runtime) -> Self {
        let listener = runtime
            .block_on(TcpListener::bind(("127.0.0.1", 0)))
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        runtime.spawn(async move {
            while let Ok((socket, _peer)) = listener.accept().await {
                tokio::spawn(serve(socket, Arc::clone(&recorded)));
            }
        });
        Self { port, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().expect("the proxy log").clone()
    }

    fn label(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

async fn serve(mut socket: TcpStream, seen: Arc<Mutex<Vec<Seen>>>) {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        match socket.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => head.extend_from_slice(buffer.get(..read).unwrap_or_default()),
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.split("\r\n");
    let target = lines.next().unwrap_or_default().to_string();
    let proxy_authorization = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("proxy-authorization")
            .then(|| value.trim().to_string())
    });
    seen.lock().expect("the proxy log").push(Seen {
        target,
        proxy_authorization,
    });
    let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 7\r\nconnection: close\r\n\r\nproxied";
    if socket.write_all(answer).await.is_ok() {
        socket.flush().await.ok();
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

/// The user settings file: a manual HTTP proxy at `port` whose credentials are the
/// keychain entry [`PROXY_SECRET`]. The file names the entry, never a value.
fn manual_proxy_settings(port: u16) -> String {
    format!(
        r#"{{"network": {{"proxy": {{
            "mode": "manual", "scheme": "http", "host": "127.0.0.1", "port": {port},
            "auth_secret": "{PROXY_SECRET}"
        }}}}}}"#
    )
}

/// A keychain holding the proxy's credentials under the key the settings' entry names.
fn keychain_with_proxy_credentials() -> Arc<MemorySecretStore> {
    let store = Arc::new(MemorySecretStore::new());
    let key = network_secret_key(&SecretRef::new(PROXY_SECRET)).expect("a valid keychain key");
    store
        .set(
            &key,
            &SecretValue::new(format!("{PROXY_USER}:{PROXY_PASSWORD}")),
        )
        .expect("the memory keychain stores it");
    store
}

/// The app's client over a real transport reading `keychain`, with the settings store
/// and the Console installed the way `main.rs` installs them (settings first), and the
/// app's own network settings wire (`pustman::wire_network_settings`). Keep the
/// subscription: dropping it stops the client following the settings.
fn app_client(
    cx: &mut TestAppContext,
    runtime: &tokio::runtime::Runtime,
    keychain: Arc<MemorySecretStore>,
    settings_json: &str,
) -> (Entity<HttpClient>, Subscription) {
    // The sends cross real sockets on the test's tokio runtime.
    cx.executor().allow_parking();
    cx.update(|cx| {
        let init = SettingsStore::init(cx, Some(settings_json));
        assert_eq!(init, Ok(()), "the network settings parse");
        console::init(cx);
    });
    let transport = ReqwestTransport::new(runtime.handle().clone())
        .with_secret_store(keychain as Arc<dyn SecretStore>);
    let client = cx.new(|_| HttpClient::new(Arc::new(transport)));
    let wire = cx.update(|cx| pustman::wire_network_settings(&client, cx));
    (client, wire)
}

fn send_input(url: &str, proxy_bypass: Option<bool>) -> SendInput {
    SendInput {
        request: HttpRequest {
            id: ItemId::new(),
            name: "network settings wire test".to_string(),
            method: Method::Get,
            url: url.to_string(),
            params: Vec::new(),
            path_variables: Vec::new(),
            headers: Vec::new(),
            body: Body::None,
            auth: Auth::Inherit,
            settings: Some(RequestSettings {
                // A direct send to a `.test` name fails; never wait long for it.
                timeout_ms: Some(5_000),
                proxy_bypass,
                ..RequestSettings::default()
            }),
            examples: Vec::new(),
            extra: BTreeMap::new(),
        },
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_, _| None),
    }
}

/// Every Console entry's own text, unredacted by any export: what the panel shows.
fn console_text(cx: &mut TestAppContext) -> String {
    cx.read(|cx| {
        cx.global::<ConsoleStore>()
            .entries()
            .iter()
            .map(|entry| {
                format!(
                    "{}\n{}\n{}\n",
                    entry.url, entry.raw_request, entry.raw_response
                )
            })
            .collect()
    })
}

#[gpui::test]
async fn test_a_send_goes_through_the_configured_proxy_and_the_console_names_it(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let proxy = HttpProxy::start(&runtime);
    let (client, _network_wire) = app_client(
        cx,
        &runtime,
        keychain_with_proxy_credentials(),
        &manual_proxy_settings(proxy.port),
    );

    let outcome = client
        .update(cx, |client, cx| {
            client.send_request(send_input("http://api.example.test/users", None), cx)
        })
        .await
        .expect("the proxy answers");
    assert_eq!(outcome.response.status, 200);

    let seen = proxy.seen();
    assert_eq!(seen.len(), 1, "the send went through the proxy: {seen:?}");
    assert_eq!(seen[0].target, "GET http://api.example.test/users HTTP/1.1");
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{PROXY_USER}:{PROXY_PASSWORD}"))
    );
    assert_eq!(
        seen[0].proxy_authorization.as_deref(),
        Some(expected.as_str()),
        "the proxy credentials come from the keychain entry the settings name"
    );

    cx.update(|cx| record_outcome(&outcome, cx));
    let console = console_text(cx);
    assert!(
        console.contains(&format!("Sent through the proxy at {}.", proxy.label())),
        "the Console names the proxy: {console}"
    );
    for secret in [PROXY_PASSWORD, expected.as_str()] {
        assert!(
            !console.contains(secret),
            "the proxy credentials never reach the Console"
        );
    }
    assert!(
        !format!("{outcome:?}").contains(PROXY_PASSWORD),
        "nor the outcome's Debug"
    );
}

#[gpui::test]
async fn test_the_bypass_toggle_sends_direct(cx: &mut TestAppContext) {
    let runtime = runtime();
    let proxy = HttpProxy::start(&runtime);
    let (client, _network_wire) = app_client(
        cx,
        &runtime,
        keychain_with_proxy_credentials(),
        &manual_proxy_settings(proxy.port),
    );

    // Direct to a `.test` name: only the proxy could have answered.
    let direct = client
        .update(cx, |client, cx| {
            client.send_request(send_input("http://api.example.test/", Some(true)), cx)
        })
        .await;
    assert!(direct.is_err(), "nothing answers a direct `.test` send");
    assert!(
        proxy.seen().is_empty(),
        "a bypassing request went through the proxy"
    );

    // Turning the toggle back to "use global default" uses the proxy again.
    let proxied = client
        .update(cx, |client, cx| {
            client.send_request(send_input("http://api.example.test/", Some(false)), cx)
        })
        .await
        .expect("the proxy answers");
    assert_eq!(proxied.response.status, 200);
    assert_eq!(proxy.seen().len(), 1);
}

#[gpui::test]
async fn test_a_settings_change_applies_to_the_next_send(cx: &mut TestAppContext) {
    let runtime = runtime();
    let proxy = HttpProxy::start(&runtime);
    let (client, _network_wire) = app_client(
        cx,
        &runtime,
        keychain_with_proxy_credentials(),
        &manual_proxy_settings(proxy.port),
    );

    client
        .update(cx, |client, cx| {
            client.send_request(send_input("http://api.example.test/", None), cx)
        })
        .await
        .expect("the proxy answers");
    assert_eq!(proxy.seen().len(), 1);

    cx.update(|cx| {
        let reload = SettingsStore::reload(cx, Some(r#"{"network": {"proxy": {"mode": "none"}}}"#));
        assert_eq!(reload, Ok(()));
    });
    let direct = client
        .update(cx, |client, cx| {
            client.send_request(send_input("http://api.example.test/", None), cx)
        })
        .await;
    assert!(
        direct.is_err(),
        "with no proxy the `.test` name goes direct"
    );
    assert_eq!(
        proxy.seen().len(),
        1,
        "the next send no longer uses the proxy"
    );
}

#[gpui::test]
async fn test_a_missing_proxy_secret_fails_naming_the_entry(cx: &mut TestAppContext) {
    let runtime = runtime();
    let proxy = HttpProxy::start(&runtime);
    let (client, _network_wire) = app_client(
        cx,
        &runtime,
        Arc::new(MemorySecretStore::new()),
        &manual_proxy_settings(proxy.port),
    );

    let error = client
        .update(cx, |client, cx| {
            client.send_request(send_input("http://api.example.test/", None), cx)
        })
        .await
        .expect_err("no credentials, no send");
    let PipelineError::Transport(error @ TransportError::Proxy { .. }) = error else {
        panic!("a proxy error, got {error:?}");
    };
    let message = error.user_message();
    assert!(
        message.contains(PROXY_SECRET),
        "the error names the keychain entry: {message}"
    );
    assert!(proxy.seen().is_empty(), "nothing went to the proxy");
}
