//! How a session's proxy hop fails: which system proxies it speaks to, and what a
//! refused `CONNECT` tunnel tells the user.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::{system_proxy_scheme, through, tunnel_failure};
use crate::error::TransportError;

fn reason(error: TransportError) -> String {
    match error {
        TransportError::Proxy { reason } => reason,
        other => panic!("expected a proxy error, got {other:?}"),
    }
}

#[test]
fn test_a_system_proxy_speaks_socks5_only_for_socks5_and_socks5h() {
    for scheme in ["socks5", "socks5h", "SOCKS5H"] {
        assert_eq!(
            system_proxy_scheme(scheme, "socks5://proxy.example:1080").ok(),
            Some(api_model::ProxyScheme::Socks5),
            "{scheme}"
        );
    }
    assert_eq!(
        system_proxy_scheme("http", "http://proxy.example:3128").ok(),
        Some(api_model::ProxyScheme::Http)
    );
    assert_eq!(
        system_proxy_scheme("https", "https://proxy.example:3128").ok(),
        Some(api_model::ProxyScheme::Https)
    );
}

#[test]
fn test_a_system_proxy_with_another_scheme_is_refused_by_name() {
    for scheme in ["socks4", "socks4a", "ftp"] {
        let label = format!("{scheme}://proxy.example:1080");
        let error = system_proxy_scheme(scheme, &label).expect_err(scheme);
        let reason = reason(error);
        assert!(reason.contains(&label), "{reason}");
        assert!(reason.contains("HTTP or SOCKS5"), "{reason}");
    }
}

#[test]
fn test_a_tunnel_failure_keeps_its_category() {
    let label = "http://proxy.example:3128";
    let auth = reason(tunnel_failure(
        "tunnel error: proxy authorization required",
        label,
    ));
    assert!(
        auth.contains("407") && auth.contains("credentials"),
        "{auth}"
    );
    let unreachable = reason(tunnel_failure(
        "tunnel error: failed to create underlying connection",
        label,
    ));
    assert_eq!(
        unreachable,
        format!("Could not connect to the proxy at {label}.")
    );
    let refused = reason(tunnel_failure("tunnel error: unsuccessful", label));
    assert!(refused.contains("refused to open a tunnel"), "{refused}");
}

#[tokio::test]
async fn test_a_407_from_the_proxy_reads_as_a_credentials_problem_without_the_credentials() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    let proxy = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut request = vec![0_u8; 4096];
        let _read = socket.read(&mut request).await.expect("reads the CONNECT");
        socket
            .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
            .await
            .expect("answers");
    });
    let label = format!("http://{address}");
    let password = "password-REDACTED-example";

    let error = through(
        api_model::ProxyScheme::Http,
        &label,
        Some(("user".to_string(), password.to_string())),
        "http://server.example:80".parse().expect("a target"),
        &label,
    )
    .await
    .expect_err("the proxy refuses");

    proxy.await.expect("the proxy ran");
    let reason = reason(error);
    assert!(reason.contains("407"), "{reason}");
    assert!(reason.contains(&label), "{reason}");
    assert!(!reason.contains(password), "{reason}");
}
