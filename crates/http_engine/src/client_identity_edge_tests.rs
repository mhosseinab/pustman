//! The edges of client certificates and the CA bundle (REQ-HTTP-10): who a certificate
//! is presented to, what a failure names, and what a cached client keeps.

use std::sync::atomic::Ordering;

use api_model::{ClientCertificate, ClientCertificateKind, NetworkSettings};
use rcgen::ExtendedKeyUsagePurpose;

use crate::client_identity::certificate_for;
use crate::client_identity::tests::{Authority, HOST, send, settings, start_server, write};
use crate::{ReqwestTransport, TransportError};

fn pem_certificate(pattern: &str) -> ClientCertificate {
    ClientCertificate {
        host_pattern: pattern.to_string(),
        kind: ClientCertificateKind::Pem {
            cert_path: "client.crt".into(),
            key_path: "client.key".into(),
        },
    }
}

#[test]
fn a_wildcard_client_certificate_covers_exactly_one_label() {
    let network = NetworkSettings {
        client_certificates: vec![pem_certificate("*.example.com")],
        ..NetworkSettings::default()
    };
    let covered = |host: &str| certificate_for(&network, host).is_some();

    assert!(covered("api.example.com"));
    assert!(covered("API.Example.com."));
    assert!(
        !covered("a.b.example.com"),
        "a wildcard is one label (RFC 6125)"
    );
    assert!(!covered("example.com"));
    assert!(!covered("badexample.com"));
}

#[test]
fn a_wildcard_never_covers_an_ip_address() {
    let network = NetworkSettings {
        client_certificates: vec![pem_certificate("*.0.0.1")],
        ..NetworkSettings::default()
    };
    assert!(certificate_for(&network, "127.0.0.1").is_none());
}

#[test]
fn a_deeper_exact_pattern_still_wins_over_the_wildcard() {
    let network = NetworkSettings {
        client_certificates: vec![
            pem_certificate("*.example.com"),
            pem_certificate("a.b.example.com"),
        ],
        ..NetworkSettings::default()
    };
    let chosen = certificate_for(&network, "a.b.example.com").map(|c| c.host_pattern.as_str());
    assert_eq!(chosen, Some("a.b.example.com"));
}

#[tokio::test]
async fn a_host_without_a_configured_certificate_is_never_shown_one() {
    let server_ca = Authority::new("pustman test server CA");
    let client_ca = Authority::new("pustman test client CA");
    let server = start_server(&server_ca, Some(&client_ca)).await;
    let (certificate, key) = client_ca.issue(&["client.test"], ExtendedKeyUsagePurpose::ClientAuth);
    let directory = tempfile::tempdir().expect("a temp dir");
    let ca_bundle = write(directory.path(), "server-ca.pem", server_ca.pem());
    let cert_path = write(directory.path(), "client.crt", certificate.pem());
    let key_path = write(directory.path(), "client.key", key.serialize_pem());
    let mut send_settings = settings(
        Some(ca_bundle),
        Some(ClientCertificateKind::Pem {
            cert_path,
            key_path,
        }),
    );
    send_settings.network.client_certificates[0].host_pattern = "other.test".to_string();
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());

    send(&transport, &server.url, send_settings)
        .await
        .expect_err("the server demands a certificate nobody configured for it");

    assert!(!server.saw_client_certificate.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_file_that_is_not_a_pfx_names_the_file() {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = write(directory.path(), "notes.pfx", "plain text, not PKCS#12");
    let error = send(
        &ReqwestTransport::new(tokio::runtime::Handle::current()),
        &url::Url::parse(&format!("https://{HOST}:9/")).expect("a URL"),
        settings(
            None,
            Some(ClientCertificateKind::Pfx {
                path,
                passphrase_secret: None,
            }),
        ),
    )
    .await
    .expect_err("an unreadable PFX never sends");

    let message = error.user_message();
    assert!(message.contains("notes.pfx"), "{message}");
    assert!(message.contains("not a PFX file"), "{message}");
}

#[tokio::test]
async fn a_key_that_does_not_match_the_certificate_names_the_key_file() {
    let authority = Authority::new("pustman test client CA");
    let (certificate, _key) =
        authority.issue(&["client.test"], ExtendedKeyUsagePurpose::ClientAuth);
    let (_other, other_key) = authority.issue(&["other.test"], ExtendedKeyUsagePurpose::ClientAuth);
    let directory = tempfile::tempdir().expect("a temp dir");
    let cert_path = write(directory.path(), "client.crt", certificate.pem());
    let key_path = write(directory.path(), "stray.key", other_key.serialize_pem());

    let error = send(
        &ReqwestTransport::new(tokio::runtime::Handle::current()),
        &url::Url::parse(&format!("https://{HOST}:9/")).expect("a URL"),
        settings(
            None,
            Some(ClientCertificateKind::Pem {
                cert_path,
                key_path,
            }),
        ),
    )
    .await
    .expect_err("a mismatched key never sends");

    let message = error.user_message();
    assert!(message.contains("stray.key"), "{message}");
    assert!(message.contains("does not match"), "{message}");
}

#[tokio::test]
async fn a_replaced_certificate_evicts_the_client_holding_the_old_key() {
    let server_ca = Authority::new("pustman test server CA");
    let client_ca = Authority::new("pustman test client CA");
    let server = start_server(&server_ca, Some(&client_ca)).await;
    let directory = tempfile::tempdir().expect("a temp dir");
    let ca_bundle = write(directory.path(), "server-ca.pem", server_ca.pem());
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());

    let mut keys = Vec::new();
    for _ in 0..2 {
        let (certificate, key) =
            client_ca.issue(&["client.test"], ExtendedKeyUsagePurpose::ClientAuth);
        let cert_path = write(directory.path(), "client.crt", certificate.pem());
        let key_path = write(directory.path(), "client.key", key.serialize_pem());
        let response = send(
            &transport,
            &server.url,
            settings(
                Some(ca_bundle.clone()),
                Some(ClientCertificateKind::Pem {
                    cert_path,
                    key_path,
                }),
            ),
        )
        .await
        .expect("the current certificate passes");
        assert_eq!(response.status, 200);
        keys.push(key.serialize_pem());
    }

    let debug = format!("{transport:?}");
    assert_eq!(
        debug.matches("LoadedIdentity").count(),
        1,
        "the client built with the replaced key is still cached: {debug}"
    );
    assert!(debug.contains("client.crt"), "{debug}");
    for key in keys {
        let body_line = key.lines().nth(1).unwrap_or_default();
        assert!(!debug.contains(body_line), "key material reached Debug");
    }
    assert!(!debug.contains("PRIVATE KEY"));
}

#[tokio::test]
async fn a_missing_ca_bundle_names_the_file_and_never_sends() {
    let private_ca = Authority::new("pustman test private CA");
    let server = start_server(&private_ca, None).await;
    let directory = tempfile::tempdir().expect("a temp dir");
    let missing = directory.path().join("gone-ca.pem");

    let error = send(
        &ReqwestTransport::new(tokio::runtime::Handle::current()),
        &server.url,
        settings(Some(missing), None),
    )
    .await
    .expect_err("a configured bundle that cannot be read fails the send");

    assert!(matches!(error, TransportError::Io { .. }), "{error:?}");
    let message = error.user_message();
    assert!(message.contains("gone-ca.pem"), "{message}");
    assert!(message.contains("file not found"), "{message}");
}

#[tokio::test]
async fn disabling_verification_per_request_still_works_with_a_bundle_configured() {
    let unknown_ca = Authority::new("pustman test unknown CA");
    let server = start_server(&unknown_ca, None).await;
    let mut send_settings = settings(Some("never-read-ca.pem".into()), None);
    send_settings.verify_tls = false;

    let response = send(
        &ReqwestTransport::new(tokio::runtime::Handle::current()),
        &server.url,
        send_settings,
    )
    .await
    .expect("verification off accepts the server, and the unused bundle is not read");
    assert_eq!(response.status, 200);
}

#[tokio::test]
async fn a_client_certificate_is_never_sent_through_an_https_proxy() {
    let mut send_settings = settings(
        None,
        Some(ClientCertificateKind::Pem {
            cert_path: "never-read.crt".into(),
            key_path: "never-read.key".into(),
        }),
    );
    send_settings.network.client_certificates[0].host_pattern = "mtls.example.test".to_string();
    send_settings.network.proxy.mode = api_model::ProxyMode::Manual {
        scheme: api_model::ProxyScheme::Https,
        host: "proxy.example.test".to_string(),
        port: 3128,
        auth_secret: None,
    };

    let error = send(
        &ReqwestTransport::new(tokio::runtime::Handle::current()),
        &url::Url::parse("https://mtls.example.test/").expect("a URL"),
        send_settings,
    )
    .await
    .expect_err("the proxy would be offered the server's client certificate");

    assert!(matches!(error, TransportError::Proxy { .. }), "{error:?}");
    assert!(error.user_message().contains("HTTPS proxy"), "{error:?}");
}
