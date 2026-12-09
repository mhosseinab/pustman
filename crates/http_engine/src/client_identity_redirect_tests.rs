//! Client certificates are chosen per hop (REQ-HTTP-10): a redirect from a host with a
//! configured certificate to another host never carries the first host's certificate,
//! and a hop onto a host with one presents it there. Two in-process rustls listeners on
//! 127.0.0.1 stand for the two hosts, one reached by IP and one as `localhost`; each
//! accepts a client certificate without demanding one and records whether it saw one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use api_model::{ClientCertificate, ClientCertificateKind};
use rcgen::ExtendedKeyUsagePurpose;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

use crate::ReqwestTransport;
use crate::client_identity::tests::{Authority, HOST, send, settings, write};

/// The second host: a name the first host's certificate pattern does not cover.
const OTHER_HOST: &str = "localhost";

/// An HTTPS listener on 127.0.0.1 whose certificate names `name`. It accepts a client
/// certificate `client_ca` issued — without demanding one — and records whether one was
/// shown. It answers with `redirect_to` as a 302, or `200 ok` without one.
struct HopServer {
    port: u16,
    saw_client_certificate: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for HopServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_hop_server(
    server_authority: &Authority,
    client_ca: &Authority,
    name: &str,
    redirect_to: Option<String>,
) -> HopServer {
    let (certificate, key) = server_authority.issue(&[name], ExtendedKeyUsagePurpose::ServerAuth);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    let client_ca_der =
        CertificateDer::from_pem_slice(client_ca.pem().as_bytes()).expect("the client CA in PEM");
    roots.add(client_ca_der).expect("the client CA as a root");
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        provider.clone(),
    )
    .allow_unauthenticated()
    .build()
    .expect("a client verifier");
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![certificate.der().clone()],
            PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )
        .expect("a server config");
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind((HOST, 0))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("a bound address").port();
    let saw_client_certificate = Arc::new(AtomicBool::new(false));
    let seen = saw_client_certificate.clone();
    let response = match redirect_to {
        Some(location) => format!(
            "HTTP/1.1 302 Found\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        ),
        None => "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok".to_string(),
    };
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _peer)) = listener.accept().await else {
                continue;
            };
            let acceptor = acceptor.clone();
            let seen = seen.clone();
            let response = response.clone();
            tokio::spawn(async move {
                let Ok(mut stream) = acceptor.accept(stream).await else {
                    return;
                };
                if stream
                    .get_ref()
                    .1
                    .peer_certificates()
                    .is_some_and(|chain| !chain.is_empty())
                {
                    seen.store(true, Ordering::SeqCst);
                }
                let mut request = Vec::new();
                let mut buffer = [0_u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                if stream.write_all(response.as_bytes()).await.is_ok() {
                    stream.shutdown().await.ok();
                }
            });
        }
    });
    HopServer {
        port,
        saw_client_certificate,
        task,
    }
}

/// Send to `first_host`'s server, which redirects to `second_host`'s, presenting a client
/// certificate configured for `certificate_host` only. Returns whether each server saw a
/// client certificate.
async fn redirect_with_certificate_for(
    first_host: &str,
    second_host: &str,
    certificate_host: &str,
) -> (bool, bool) {
    let server_ca = Authority::new("pustman test server CA");
    let client_ca = Authority::new("pustman test client CA");
    let second = start_hop_server(&server_ca, &client_ca, second_host, None).await;
    let first = start_hop_server(
        &server_ca,
        &client_ca,
        first_host,
        Some(format!("https://{second_host}:{}/landing", second.port)),
    )
    .await;
    let (certificate, key) = client_ca.issue(&["client.test"], ExtendedKeyUsagePurpose::ClientAuth);
    let directory = tempfile::tempdir().expect("a temp dir");
    let ca_bundle = write(directory.path(), "server-ca.pem", server_ca.pem());
    let cert_path = write(directory.path(), "client.crt", certificate.pem());
    let key_path = write(directory.path(), "client.key", key.serialize_pem());
    let mut send_settings = settings(Some(ca_bundle), None);
    send_settings.network.client_certificates = vec![ClientCertificate {
        host_pattern: certificate_host.to_string(),
        kind: ClientCertificateKind::Pem {
            cert_path,
            key_path,
        },
    }];
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());
    let url = Url::parse(&format!("https://{first_host}:{}/start", first.port)).expect("a URL");

    let response = send(&transport, &url, send_settings)
        .await
        .expect("both hops complete");

    assert_eq!(response.status, 200, "the redirect was followed");
    assert_eq!(
        response.redirects.len(),
        1,
        "one hop: {:?}",
        response.redirects
    );
    (
        first.saw_client_certificate.load(Ordering::SeqCst),
        second.saw_client_certificate.load(Ordering::SeqCst),
    )
}

#[tokio::test]
async fn a_redirect_to_another_host_does_not_carry_the_first_hosts_certificate() {
    let (first_saw, second_saw) = redirect_with_certificate_for(HOST, OTHER_HOST, HOST).await;

    assert!(first_saw, "the configured host is shown its certificate");
    assert!(
        !second_saw,
        "the redirect target has no certificate configured and is shown none"
    );
}

#[tokio::test]
async fn a_redirect_onto_a_host_with_a_certificate_presents_it_on_that_hop() {
    let (first_saw, second_saw) = redirect_with_certificate_for(OTHER_HOST, HOST, HOST).await;

    assert!(!first_saw, "the first host has no certificate configured");
    assert!(
        second_saw,
        "the hop onto the configured host presents its certificate"
    );
}
