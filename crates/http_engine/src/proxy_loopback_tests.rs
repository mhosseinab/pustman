//! Loopback never goes through a proxy (REQ-HTTP-11, carried from the review): a
//! plain-http request to this machine — an OAuth token or redirect endpoint on loopback —
//! is allowed on the premise that it never leaves the machine, so neither a configured
//! proxy nor the environment's `HTTP_PROXY` may carry it off.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{NetworkSettings, ProxyConfig, ProxyMode, ProxyScheme};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use crate::proxy::{Route, route};
use crate::{RequestBody, ReqwestTransport, ResolvedRequest, SendSettings, TestServer, Transport};

const WAIT: Duration = Duration::from_secs(10);

fn settings(mode: ProxyMode) -> SendSettings {
    SendSettings {
        network: NetworkSettings {
            proxy: ProxyConfig {
                mode,
                no_proxy: Vec::new(),
            },
            ..NetworkSettings::default()
        },
        ..SendSettings::default()
    }
}

fn manual(port: u16) -> ProxyMode {
    ProxyMode::Manual {
        scheme: ProxyScheme::Http,
        host: "127.0.0.1".to_string(),
        port,
        auth_secret: None,
    }
}

#[tokio::test]
async fn test_a_loopback_request_goes_direct_while_a_proxy_is_configured() {
    // A "proxy" that only counts the connections it accepts.
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a loopback listener");
    let proxy_port = listener.local_addr().expect("the bound address").port();
    let proxied = Arc::new(Mutex::new(0usize));
    let counter = Arc::clone(&proxied);
    tokio::spawn(async move {
        while let Ok((mut socket, _peer)) = listener.accept().await {
            *counter.lock().expect("the counter") += 1;
            let mut buffer = [0u8; 1024];
            if !matches!(socket.read(&mut buffer).await, Ok(read) if read > 0) {
                continue;
            }
            socket
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n")
                .await
                .ok();
        }
    });
    let server = TestServer::start().await.expect("a test server");
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());

    let request = ResolvedRequest::new(
        api_model::Method::Post,
        server.url().as_str(),
        Vec::new(),
        RequestBody::Bytes(b"grant_type=client_credentials".to_vec()),
        settings(manual(proxy_port)),
    )
    .expect("a valid request");
    let response = tokio::time::timeout(WAIT, transport.send(request))
        .await
        .expect("the send finished in time")
        .expect("a direct send");

    assert_eq!(response.status, 200);
    assert_eq!(server.requests().len(), 1, "the server got the request");
    assert_eq!(
        *proxied.lock().expect("the counter"),
        0,
        "it went via the proxy"
    );

    // Every loopback spelling goes direct under the system proxy too, so an
    // environment `HTTP_PROXY` without `NO_PROXY=localhost` never sees it.
    let cases: &[(&str, bool)] = &[
        ("http://127.0.0.1:8080/token", true),
        ("http://127.8.9.10/", true),
        ("http://[::1]:8080/", true),
        ("http://[::ffff:127.0.0.1]/", true),
        ("http://localhost/", true),
        ("http://LOCALHOST./", true),
        ("http://idp.localhost:9000/", true),
        ("http://128.0.0.1/", false),
        ("http://[::2]/", false),
        ("http://notlocalhost.test/", false),
        ("http://localhost.example.test/", false),
    ];
    for mode in [ProxyMode::System, manual(3128)] {
        let settings = settings(mode);
        for (url, direct) in cases {
            let url = Url::parse(url).expect("a valid URL");
            let chosen = route(&settings, &url).expect("a valid proxy");
            assert_eq!(chosen == Route::Direct, *direct, "{url}: {chosen:?}");
        }
    }
}
