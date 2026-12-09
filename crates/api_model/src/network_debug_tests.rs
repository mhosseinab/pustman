//! A manual proxy host pasted with credentials never prints them (PRD §7).

use crate::{ProxyMode, ProxyScheme};

#[test]
fn test_a_proxy_host_with_userinfo_prints_without_the_password() {
    let mode = ProxyMode::Manual {
        scheme: ProxyScheme::Http,
        host: "http://user:password-REDACTED-example@proxy.example".to_string(),
        port: 8080,
        auth_secret: None,
    };

    let debug = format!("{mode:?}");

    assert!(!debug.contains("password-REDACTED-example"), "{debug}");
    assert!(!debug.contains("user:"), "{debug}");
    assert!(debug.contains("proxy.example"), "{debug}");
    assert!(debug.contains("8080"), "{debug}");
}

#[test]
fn test_a_plain_proxy_host_prints_as_it_is() {
    let mode = ProxyMode::Manual {
        scheme: ProxyScheme::Socks5,
        host: "proxy.example".to_string(),
        port: 1080,
        auth_secret: None,
    };
    assert_eq!(
        format!("{mode:?}"),
        r#"Manual { scheme: Socks5, host: "proxy.example", port: 1080, auth_secret: None }"#
    );
    assert_eq!(format!("{:?}", ProxyMode::System), "System");
}
