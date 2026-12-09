//! `Display` of a transport error is the fixed sentence the logs may carry: it never quotes
//! the host, address or path behind it (the UI gets those through `user_message`).

use crate::TransportError;

#[test]
fn test_dns_connect_and_file_not_found_display_never_quote_host_address_or_path() {
    let host = "internal-host-REDACTED-example";
    let address = "10.0.0.9:4411";
    let path = "/home/someone/REDACTED-example/id_rsa";
    for (error, raw) in [
        (
            TransportError::Dns {
                host: host.to_string(),
            },
            host,
        ),
        (
            TransportError::Connect {
                address: address.to_string(),
            },
            address,
        ),
        (
            TransportError::FileNotFound {
                path: path.to_string(),
            },
            path,
        ),
    ] {
        let display = error.to_string();
        assert!(
            !display.contains(raw),
            "{raw} leaked through Display: {display}"
        );
        assert!(!display.is_empty());
    }
}
