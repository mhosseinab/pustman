//! Sends through the configured proxy (REQ-HTTP-11): a manual HTTP proxy and a SOCKS5
//! one carry the request, `NO_PROXY` and the per-request bypass go direct, and the
//! proxy's credentials come from the keychain alone.
//!
//! The proxies are loopback servers of this file's own: an HTTP proxy that answers a
//! forwarded request itself (so the upstream host never has to exist), and a SOCKS5
//! proxy that resolves every name to loopback and tunnels to the real [`TestServer`].
//! Every scenario configures a MANUAL proxy: the system one reads this process's
//! environment, which a test cannot own. Targets are `.test` names, never loopback
//! addresses: loopback always goes direct (`proxy_loopback_tests.rs`), and a direct send
//! to a `.test` name fails without reaching any proxy.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{NetworkSettings, ProxyConfig, ProxyMode, ProxyScheme, SecretRef};
use base64::Engine as _;
use secrets::{MemorySecretStore, SecretStore, SecretValue};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use super::{Route, network_secret_key, route};
use crate::{
    RequestBody, ReqwestTransport, ResolvedRequest, SendSettings, TestServer, Transport,
    TransportError,
};

/// Long enough for a loopback exchange on a loaded machine, short enough that a proxy
/// that never answers fails the test instead of hanging it.
const WAIT: Duration = Duration::from_secs(10);

/// The header the HTTP test proxy marks its own answers with.
const VIA_TEST_PROXY: &str = "x-via-test-proxy";

/// What one proxy saw of one connection: the request line (HTTP) or the `host:port`
/// target (SOCKS5), and the `Proxy-Authorization` it carried, if any.
#[derive(Clone, Debug, Default)]
struct Seen {
    target: String,
    proxy_authorization: Option<String>,
}

/// A loopback forward proxy speaking HTTP/1.1. It never contacts the upstream: it
/// records the request and answers `200 proxied` itself — or `407` when it requires
/// credentials and the request's `Proxy-Authorization` is not `required_authorization`.
struct HttpProxy {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl HttpProxy {
    async fn start(required_authorization: Option<String>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((socket, _peer)) = listener.accept().await {
                let recorded = Arc::clone(&recorded);
                let required = required_authorization.clone();
                tokio::spawn(serve_http_proxy_connection(socket, recorded, required));
            }
        });
        Self { port, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().expect("the proxy log").clone()
    }
}

async fn serve_http_proxy_connection(
    mut socket: TcpStream,
    seen: Arc<Mutex<Vec<Seen>>>,
    required_authorization: Option<String>,
) {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        match socket.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => head.extend_from_slice(&buffer[..read]),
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
    let authorized = required_authorization
        .as_ref()
        .is_none_or(|required| proxy_authorization.as_ref() == Some(required));
    seen.lock().expect("the proxy log").push(Seen {
        target,
        proxy_authorization,
    });
    let answer: &[u8] = if authorized {
        b"HTTP/1.1 200 OK\r\nx-via-test-proxy: yes\r\ncontent-length: 7\r\nconnection: close\r\n\r\nproxied"
    } else {
        b"HTTP/1.1 407 Proxy Authentication Required\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    };
    if socket.write_all(answer).await.is_ok() {
        socket.flush().await.ok();
    }
}

/// A loopback SOCKS5 proxy (RFC 1928) without authentication: it records each CONNECT
/// target and tunnels the connection to that port on `127.0.0.1` — its own "DNS" maps
/// every name to loopback, which is what lets a `.test` name reach the test server.
struct Socks5Proxy {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Socks5Proxy {
    async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((socket, _peer)) = listener.accept().await {
                tokio::spawn(serve_socks5_connection(socket, Arc::clone(&recorded)));
            }
        });
        Self { port, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().expect("the proxy log").clone()
    }
}

async fn serve_socks5_connection(
    mut socket: TcpStream,
    seen: Arc<Mutex<Vec<Seen>>>,
) -> std::io::Result<()> {
    // Greeting: version 5, the offered methods. Username/password (RFC 1929) when the
    // client offers it, recording the exact bytes; otherwise "no authentication".
    let mut greeting = [0u8; 2];
    socket.read_exact(&mut greeting).await?;
    let mut methods = vec![0u8; usize::from(greeting[1])];
    socket.read_exact(&mut methods).await?;
    let mut credentials = None;
    if methods.contains(&2) {
        socket.write_all(&[5, 2]).await?;
        let mut version_and_length = [0u8; 2];
        socket.read_exact(&mut version_and_length).await?;
        let mut username = vec![0u8; usize::from(version_and_length[1])];
        socket.read_exact(&mut username).await?;
        let mut length = [0u8; 1];
        socket.read_exact(&mut length).await?;
        let mut password = vec![0u8; usize::from(length[0])];
        socket.read_exact(&mut password).await?;
        credentials = Some(format!(
            "{}:{}",
            String::from_utf8_lossy(&username),
            String::from_utf8_lossy(&password)
        ));
        socket.write_all(&[1, 0]).await?;
    } else {
        socket.write_all(&[5, 0]).await?;
    }

    // Request: version, CONNECT, reserved, then the address in one of three forms.
    let mut request = [0u8; 4];
    socket.read_exact(&mut request).await?;
    let host = match request[3] {
        1 => {
            let mut octets = [0u8; 4];
            socket.read_exact(&mut octets).await?;
            std::net::Ipv4Addr::from(octets).to_string()
        }
        3 => {
            let mut length = [0u8; 1];
            socket.read_exact(&mut length).await?;
            let mut name = vec![0u8; usize::from(length[0])];
            socket.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).into_owned()
        }
        _ => {
            let mut octets = [0u8; 16];
            socket.read_exact(&mut octets).await?;
            format!("[{}]", std::net::Ipv6Addr::from(octets))
        }
    };
    let mut port = [0u8; 2];
    socket.read_exact(&mut port).await?;
    let target = format!("{host}:{}", u16::from_be_bytes(port));
    seen.lock().expect("the proxy log").push(Seen {
        target: target.clone(),
        proxy_authorization: credentials,
    });

    let mut upstream = TcpStream::connect(("127.0.0.1", u16::from_be_bytes(port))).await?;
    socket.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    tokio::io::copy_bidirectional(&mut socket, &mut upstream).await?;
    Ok(())
}

/// Send settings routing through a manual proxy on loopback `port`.
fn manual_proxy(scheme: ProxyScheme, port: u16, no_proxy: &[&str]) -> SendSettings {
    manual_proxy_at(scheme, "127.0.0.1", port, None, no_proxy)
}

fn manual_proxy_at(
    scheme: ProxyScheme,
    host: &str,
    port: u16,
    auth_secret: Option<SecretRef>,
    no_proxy: &[&str],
) -> SendSettings {
    SendSettings {
        network: NetworkSettings {
            proxy: ProxyConfig {
                mode: ProxyMode::Manual {
                    scheme,
                    host: host.to_string(),
                    port,
                    auth_secret,
                },
                no_proxy: no_proxy.iter().map(|entry| entry.to_string()).collect(),
            },
            ..NetworkSettings::default()
        },
        ..SendSettings::default()
    }
}

fn get(url: &str, settings: SendSettings) -> ResolvedRequest {
    ResolvedRequest::new(
        api_model::Method::Get,
        url,
        Vec::new(),
        RequestBody::None,
        settings,
    )
    .expect("a valid request")
}

async fn send(
    transport: &ReqwestTransport,
    request: ResolvedRequest,
) -> Result<crate::Response, TransportError> {
    tokio::time::timeout(WAIT, transport.send(request))
        .await
        .expect("the send finished in time")
}

fn via_test_proxy(response: &crate::Response) -> bool {
    response
        .headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case(VIA_TEST_PROXY))
}

#[tokio::test]
async fn manual_http_proxy_used() {
    let proxy = HttpProxy::start(None).await;
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());

    // The upstream host does not exist: only a proxy can answer for it.
    let response = send(
        &transport,
        get(
            "http://api.example.test/users?page=2",
            manual_proxy(ProxyScheme::Http, proxy.port, &[]),
        ),
    )
    .await
    .expect("the proxy answers");

    assert_eq!(response.status, 200);
    assert!(
        via_test_proxy(&response),
        "the answer did not come from the proxy"
    );
    let seen = proxy.seen();
    assert_eq!(seen.len(), 1, "one request reached the proxy: {seen:?}");
    assert_eq!(
        seen[0].target, "GET http://api.example.test/users?page=2 HTTP/1.1",
        "the proxy received the request in absolute form"
    );
    assert_eq!(seen[0].proxy_authorization, None);
}

#[tokio::test]
async fn socks5_proxy_used() {
    const CREDENTIALS: &str = "alice:p%41ss:x@y-token-REDACTED-example";
    let server = TestServer::start().await.expect("a test server");
    let proxy = Socks5Proxy::start().await;
    let store = Arc::new(MemorySecretStore::new());
    let secret = SecretRef::new("socks-proxy");
    store
        .set(
            &network_secret_key(&secret).expect("a valid keychain key"),
            &SecretValue::new(CREDENTIALS),
        )
        .expect("stored");
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current())
        .with_secret_store(store as Arc<dyn SecretStore>);

    // `socks5h`: the name goes to the proxy unresolved, and only the proxy resolves it.
    let authority = format!(
        "upstream.example.test:{}",
        server.url().port().expect("a port")
    );
    let response = send(
        &transport,
        get(
            &format!("http://{authority}/"),
            manual_proxy_at(
                ProxyScheme::Socks5,
                "127.0.0.1",
                proxy.port,
                Some(secret),
                &[],
            ),
        ),
    )
    .await
    .expect("the tunnel reaches the server");

    assert_eq!(response.status, 200);
    let seen = proxy.seen();
    assert_eq!(
        seen.len(),
        1,
        "one tunnel through the SOCKS5 proxy: {seen:?}"
    );
    assert_eq!(seen[0].target, authority);
    assert_eq!(
        seen[0].proxy_authorization.as_deref(),
        Some(CREDENTIALS),
        "the SOCKS5 username/password carries the keychain value byte for byte"
    );
    assert_eq!(
        server.requests().len(),
        1,
        "the server got the tunnelled request"
    );
}

#[tokio::test]
async fn no_proxy_host_goes_direct() {
    let proxy = HttpProxy::start(None).await;
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());
    let settings = manual_proxy(ProxyScheme::Http, proxy.port, &["direct.example.test"]);

    // The listed host goes direct — and, being a `.test` name, fails there.
    let direct = send(
        &transport,
        get("http://direct.example.test/", settings.clone()),
    )
    .await;
    assert!(
        direct.as_ref().is_err(),
        "only the proxy can answer: {direct:?}"
    );
    assert!(
        proxy.seen().is_empty(),
        "a NO_PROXY host went through the proxy"
    );

    // Any other host still goes through the proxy.
    let response = send(&transport, get("http://proxied.example.test/", settings))
        .await
        .expect("the proxy answers");
    assert!(via_test_proxy(&response));
    assert_eq!(proxy.seen().len(), 1);

    // The decision is reqwest's own `NO_PROXY` matching (hyper-util's matcher): IP
    // literals match exactly or by CIDR, never by label suffix; IPv6 compares without
    // brackets; a domain matches itself and its subdomains on a label boundary.
    let cases: &[(&str, &str, bool)] = &[
        ("10.0.0.0/8", "http://10.1.2.3/", true),
        ("10.0.0.0/8", "http://110.1.2.3/", false),
        ("10.0.0.1", "http://10.0.0.1:8080/", true),
        ("10.0.0.1", "http://10.0.0.10/", false),
        ("0.0.1", "http://10.0.0.1/", false),
        ("2001:db8::1", "http://[2001:db8::1]:8080/", true),
        ("[2001:db8::1]", "http://[2001:db8::1]/", true),
        ("2001:db8::1", "http://[2001:db8::10]/", false),
        ("2001:db8::/32", "http://[2001:db8:5::7]/", true),
        ("fd00::/8", "http://[fd12::3]/", true),
        ("fd00::/8", "http://[fe80::1]/", false),
        ("example.com", "http://example.com/", true),
        ("example.com", "http://api.example.com/", true),
        ("example.com", "http://badexample.com/", false),
        (".example.com", "http://api.example.com/", true),
        ("*.example.com", "http://api.example.com/", true),
        ("*.example.com", "http://badexample.com/", false),
        ("EXAMPLE.com.", "http://Example.COM./", true),
        ("*", "http://10.9.8.7/", true),
        ("*", "http://anything.test/", true),
        ("", "http://anything.test/", false),
    ];
    for (entry, url, direct) in cases {
        let settings = manual_proxy(ProxyScheme::Http, 3128, &[entry]);
        let url = Url::parse(url).expect("a valid URL");
        let chosen = route(&settings, &url).expect("a valid proxy");
        assert_eq!(
            chosen == Route::Direct,
            *direct,
            "NO_PROXY `{entry}` for {url}: {chosen:?}"
        );
    }
}

#[tokio::test]
async fn per_request_bypass_goes_direct() {
    let proxy = HttpProxy::start(None).await;
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());

    // Bypassed, the request goes direct — and, being for a `.test` name, fails there.
    let mut settings = manual_proxy(ProxyScheme::Http, proxy.port, &[]);
    settings.proxy_bypass = true;
    let direct = send(
        &transport,
        get("http://api.example.test/", settings.clone()),
    )
    .await;
    assert!(
        direct.as_ref().is_err(),
        "only the proxy can answer: {direct:?}"
    );
    assert!(
        proxy.seen().is_empty(),
        "a bypassing request went through the proxy"
    );

    // The same settings without the bypass do go through the proxy: the bypass, not
    // the address, sent the first request direct.
    settings.proxy_bypass = false;
    let response = send(&transport, get("http://api.example.test/", settings))
        .await
        .expect("the proxy answers");
    assert!(via_test_proxy(&response));
    assert_eq!(proxy.seen().len(), 1);
}

#[tokio::test]
async fn proxy_password_comes_from_secret_store() {
    const PASSWORD: &str = "token-REDACTED-example";
    // `%41` must reach the proxy as those three characters, never decoded to `A`; `:`
    // and `@` must survive the userinfo the credentials pass through on the way.
    const ROTATED: &str = "p%41ss:x@y-token-REDACTED-rotated";
    let basic = |credentials: &str| {
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(credentials)
        )
    };
    let proxy = HttpProxy::start(Some(basic(&format!("alice:{ROTATED}")))).await;
    let store = Arc::new(MemorySecretStore::new());
    let secret = SecretRef::new("corp-proxy");
    let key = network_secret_key(&secret).expect("a valid keychain key");
    store
        .set(&key, &SecretValue::new(format!("alice:{PASSWORD}")))
        .expect("stored");
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current())
        .with_secret_store(Arc::clone(&store) as Arc<dyn SecretStore>);
    let settings = manual_proxy_at(
        ProxyScheme::Http,
        "127.0.0.1",
        proxy.port,
        Some(secret.clone()),
        &[],
    );
    let settings_debug = format!("{settings:?}");
    assert!(!settings_debug.contains(PASSWORD), "{settings_debug}");

    // The stored credentials go out as the proxy's Basic credentials.
    let response = send(
        &transport,
        get("http://api.example.test/", settings.clone()),
    )
    .await
    .expect("the proxy answers");
    assert_eq!(response.status, 407, "the stale password is refused");
    assert_eq!(
        proxy.seen()[0].proxy_authorization.as_deref(),
        Some(basic(&format!("alice:{PASSWORD}")).as_str())
    );

    // A password changed in the keychain is read on the next send — the cached client
    // is keyed by the credentials, not only by the secret's name.
    store
        .set(&key, &SecretValue::new(format!("alice:{ROTATED}")))
        .expect("stored");
    let response = send(
        &transport,
        get("http://api.example.test/", settings.clone()),
    )
    .await
    .expect("the proxy answers");
    assert_eq!(response.status, 200, "the rotated password is accepted");
    assert!(via_test_proxy(&response));
    assert_eq!(
        proxy.seen()[1].proxy_authorization.as_deref(),
        Some(basic(&format!("alice:{ROTATED}")).as_str()),
        "the Basic value carries the password byte for byte"
    );

    // A credential that is not in the keychain fails the send; it never goes out
    // without one.
    let missing = manual_proxy_at(
        ProxyScheme::Http,
        "127.0.0.1",
        proxy.port,
        Some(SecretRef::new("not-set")),
        &[],
    );
    let error = send(&transport, get("http://api.example.test/", missing))
        .await
        .expect_err("an unset proxy credential fails the send");
    assert!(matches!(error, TransportError::Proxy { .. }), "{error:?}");
    assert_eq!(
        proxy.seen().len(),
        2,
        "the send without credentials must not reach the proxy"
    );

    // Credentials typed into the host are refused, never sent: they come from the
    // keychain alone, and the refusal does not echo them.
    let userinfo = manual_proxy_at(
        ProxyScheme::Http,
        &format!("mallory:{PASSWORD}@127.0.0.1"),
        proxy.port,
        None,
        &[],
    );
    let error = send(&transport, get("http://api.example.test/", userinfo))
        .await
        .expect_err("a proxy host with credentials is refused");
    assert!(matches!(error, TransportError::Proxy { .. }), "{error:?}");
    assert!(!format!("{error:?}").contains(PASSWORD), "{error:?}");
    assert!(!error.to_string().contains(PASSWORD), "{error}");
    assert!(!error.user_message().contains(PASSWORD));
    assert_eq!(
        proxy.seen().len(),
        2,
        "the send with a refused proxy host must not reach the proxy"
    );

    // Nothing a log line could print carries the password: the transport, its cached
    // client keys and the errors above.
    let transport_debug = format!("{transport:?}");
    assert!(!transport_debug.contains(PASSWORD), "{transport_debug}");
    assert!(!transport_debug.contains(ROTATED), "{transport_debug}");
    // The client built with the stale password was evicted when the rotated one
    // replaced it: one manual-proxy client is cached, not two.
    assert_eq!(
        transport_debug.matches("ProxyCredentials(").count(),
        1,
        "{transport_debug}"
    );
    assert!(transport_debug.contains("127.0.0.1"), "{transport_debug}");
}
