//! A client-certificate pattern may name a port (`host:8443`): it then covers that port
//! only, the scheme's default port included (REQ-HTTP-10).

use std::path::PathBuf;

use crate::{ClientCertificate, ClientCertificateKind, NetworkSettings};

fn certificate(pattern: &str) -> ClientCertificate {
    ClientCertificate {
        host_pattern: pattern.to_string(),
        kind: ClientCertificateKind::Pem {
            cert_path: PathBuf::from(format!("{pattern}.crt")),
            key_path: PathBuf::from(format!("{pattern}.key")),
        },
    }
}

fn network(patterns: &[&str]) -> NetworkSettings {
    NetworkSettings {
        client_certificates: patterns
            .iter()
            .map(|pattern| certificate(pattern))
            .collect(),
        ..NetworkSettings::default()
    }
}

fn chosen<'a>(network: &'a NetworkSettings, host: &str, port: Option<u16>) -> Option<&'a str> {
    network
        .certificate_for_address(host, port)
        .map(|certificate| certificate.host_pattern.as_str())
}

#[test]
fn test_a_pattern_with_a_port_covers_that_port_only() {
    let network = network(&["api.example.com:8443"]);
    assert_eq!(
        chosen(&network, "api.example.com", Some(8443)),
        Some("api.example.com:8443")
    );
    assert_eq!(chosen(&network, "api.example.com", Some(443)), None);
    assert_eq!(chosen(&network, "api.example.com", None), None);
}

#[test]
fn test_a_pattern_without_a_port_covers_every_port() {
    let network = network(&["api.example.com", "*.example.com"]);
    for port in [Some(443), Some(8443), None] {
        assert_eq!(
            chosen(&network, "api.example.com", port),
            Some("api.example.com")
        );
        assert_eq!(
            chosen(&network, "web.example.com", port),
            Some("*.example.com")
        );
    }
}

#[test]
fn test_the_port_narrows_a_wildcard_and_wins_a_tie_of_exactness() {
    let network = network(&["*.example.com", "*.example.com:8443", "api.example.com"]);
    assert_eq!(
        chosen(&network, "web.example.com", Some(8443)),
        Some("*.example.com:8443")
    );
    assert_eq!(
        chosen(&network, "web.example.com", Some(443)),
        Some("*.example.com")
    );
    assert_eq!(
        chosen(&network, "api.example.com", Some(8443)),
        Some("api.example.com"),
        "an exact host still wins over a wildcard naming the port"
    );
}

#[test]
fn test_an_ipv6_pattern_names_its_port_after_the_brackets() {
    let network = network(&["[::1]:8443", "[::2]"]);
    assert_eq!(chosen(&network, "[::1]", Some(8443)), Some("[::1]:8443"));
    assert_eq!(chosen(&network, "[::1]", Some(443)), None);
    assert_eq!(chosen(&network, "[::2]", Some(443)), Some("[::2]"));
}
