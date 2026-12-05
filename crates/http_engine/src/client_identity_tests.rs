//! Client certificates and a custom CA bundle through a real send (PRD REQ-HTTP-10):
//! every key and certificate is generated here by `rcgen`, and every server is an
//! in-process rustls listener on 127.0.0.1 — no key material is checked in.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use api_model::{ClientCertificate, ClientCertificateKind, NetworkSettings, SecretRef};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use secrets::{MemorySecretStore, SecretStore, SecretValue};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

use crate::{
    RequestBody, ReqwestTransport, ResolvedRequest, SendSettings, Transport, TransportError,
    proxy::network_secret_key,
};

/// The host every test server's certificate names and every send goes to.
pub(crate) const HOST: &str = "127.0.0.1";
/// An obviously fake passphrase (`.agents/rules/tests.md`).
pub(crate) const PASSPHRASE: &str = "passphrase-REDACTED-example";

/// A private certificate authority, its certificate in PEM, and what it issued.
pub(crate) struct Authority {
    issuer: CertifiedIssuer<'static, KeyPair>,
}

impl Authority {
    pub(crate) fn new(name: &str) -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
            rcgen::KeyUsagePurpose::DigitalSignature,
        ];
        let key = KeyPair::generate().expect("a CA key");
        let issuer = CertifiedIssuer::self_signed(params, key).expect("a CA certificate");
        Self { issuer }
    }

    pub(crate) fn pem(&self) -> String {
        self.issuer.pem()
    }

    fn der(&self) -> CertificateDer<'static> {
        self.issuer.der().clone()
    }

    /// A leaf certificate for `names`, used for `purpose`, and its key.
    pub(crate) fn issue(
        &self,
        names: &[&str],
        purpose: ExtendedKeyUsagePurpose,
    ) -> (rcgen::Certificate, KeyPair) {
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let mut params = CertificateParams::new(names).expect("leaf params");
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "pustman test leaf");
        params.extended_key_usages = vec![purpose];
        let key = KeyPair::generate().expect("a leaf key");
        let certificate = params
            .signed_by(&key, &self.issuer)
            .expect("a leaf certificate");
        (certificate, key)
    }
}

/// An HTTPS listener on 127.0.0.1 answering `200 ok` to every request. With a client
/// CA it demands a client certificate that CA issued, and records that one was shown.
pub(crate) struct TlsServer {
    pub(crate) url: Url,
    pub(crate) saw_client_certificate: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) async fn start_server(
    server_authority: &Authority,
    client_ca: Option<&Authority>,
) -> TlsServer {
    let (certificate, key) = server_authority.issue(&[HOST], ExtendedKeyUsagePurpose::ServerAuth);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("TLS versions");
    let builder = match client_ca {
        Some(authority) => {
            let mut roots = rustls::RootCertStore::empty();
            roots.add(authority.der()).expect("the client CA as a root");
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                provider,
            )
            .build()
            .expect("a client verifier");
            builder.with_client_cert_verifier(verifier)
        }
        None => builder.with_no_client_auth(),
    };
    let config = builder
        .with_single_cert(
            vec![certificate.der().clone()],
            PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )
        .expect("a server config");
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind((HOST, 0))
        .await
        .expect("bind");
    let address = listener.local_addr().expect("a bound address");
    let saw_client_certificate = Arc::new(AtomicBool::new(false));
    let seen = saw_client_certificate.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _peer)) = listener.accept().await else {
                continue;
            };
            let acceptor = acceptor.clone();
            let seen = seen.clone();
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
                let response =
                    b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";
                if stream.write_all(response).await.is_ok() {
                    stream.shutdown().await.ok();
                }
            });
        }
    });
    TlsServer {
        url: Url::parse(&format!("https://{address}/")).expect("a server URL"),
        saw_client_certificate,
        task,
    }
}

pub(crate) fn write(directory: &Path, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
    let path = directory.join(name);
    std::fs::write(&path, contents).expect("a test file");
    path
}

/// The settings of a send that trusts `ca_bundle` and presents `certificate` to [`HOST`].
pub(crate) fn settings(
    ca_bundle: Option<PathBuf>,
    certificate: Option<ClientCertificateKind>,
) -> SendSettings {
    SendSettings {
        network: NetworkSettings {
            client_certificates: certificate
                .map(|kind| ClientCertificate {
                    host_pattern: HOST.to_string(),
                    kind,
                })
                .into_iter()
                .collect(),
            ca_bundle_path: ca_bundle,
            ..NetworkSettings::default()
        },
        ..SendSettings::default()
    }
}

pub(crate) async fn send(
    transport: &ReqwestTransport,
    url: &Url,
    settings: SendSettings,
) -> Result<crate::Response, TransportError> {
    let request = ResolvedRequest::new(
        api_model::Method::Get,
        url.as_str(),
        Vec::new(),
        RequestBody::None,
        settings,
    )
    .expect("a request");
    transport.send(request).await
}

/// A PKCS#12 archive holding `certificate` and `key`, sealed with `passphrase`.
pub(crate) fn pfx(certificate: &rcgen::Certificate, key: &KeyPair, passphrase: &str) -> Vec<u8> {
    let chain = p12_keystore::PrivateKeyChain::new(
        b"client".as_slice(),
        p12_keystore::PrivateKey::from_der(&key.serialize_der()).expect("a PKCS#8 key"),
        [p12_keystore::Certificate::from_der(certificate.der()).expect("a certificate")],
    );
    let mut store = p12_keystore::KeyStore::new();
    store.add_entry(
        "client",
        p12_keystore::KeyStoreEntry::PrivateKeyChain(chain),
    );
    store.writer(passphrase).write().expect("a PFX")
}

/// A keychain holding the PFX passphrase under the name the settings use.
pub(crate) fn keychain_with(secret: &SecretRef, passphrase: &str) -> Arc<MemorySecretStore> {
    let store = Arc::new(MemorySecretStore::new());
    store
        .set(
            &network_secret_key(secret).expect("a valid keychain key"),
            &SecretValue::new(passphrase),
        )
        .expect("stored");
    store
}

#[tokio::test]
async fn pem_identity_passes_mutual_tls() {
    let server_ca = Authority::new("pustman test server CA");
    let client_ca = Authority::new("pustman test client CA");
    let server = start_server(&server_ca, Some(&client_ca)).await;
    let (certificate, key) = client_ca.issue(&["client.test"], ExtendedKeyUsagePurpose::ClientAuth);
    let directory = tempfile::tempdir().expect("a temp dir");
    let ca_bundle = write(directory.path(), "server-ca.pem", server_ca.pem());
    let cert_path = write(directory.path(), "client.crt", certificate.pem());
    let key_path = write(directory.path(), "client.key", key.serialize_pem());
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());

    let response = send(
        &transport,
        &server.url,
        settings(
            Some(ca_bundle),
            Some(ClientCertificateKind::Pem {
                cert_path,
                key_path,
            }),
        ),
    )
    .await
    .expect("the configured PEM identity completes the mutual TLS handshake");

    assert_eq!(response.status, 200);
    assert!(
        server.saw_client_certificate.load(Ordering::SeqCst),
        "the server saw no client certificate"
    );
}

#[tokio::test]
async fn pfx_with_keychain_passphrase_passes() {
    let server_ca = Authority::new("pustman test server CA");
    let client_ca = Authority::new("pustman test client CA");
    let server = start_server(&server_ca, Some(&client_ca)).await;
    let (certificate, key) = client_ca.issue(&["client.test"], ExtendedKeyUsagePurpose::ClientAuth);
    let directory = tempfile::tempdir().expect("a temp dir");
    let ca_bundle = write(directory.path(), "server-ca.pem", server_ca.pem());
    let path = write(
        directory.path(),
        "client.pfx",
        pfx(&certificate, &key, PASSPHRASE),
    );
    let secret = SecretRef::new("client-pfx");
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current())
        .with_secret_store(keychain_with(&secret, PASSPHRASE));

    let response = send(
        &transport,
        &server.url,
        settings(
            Some(ca_bundle),
            Some(ClientCertificateKind::Pfx {
                path,
                passphrase_secret: Some(secret),
            }),
        ),
    )
    .await
    .expect("the PFX opened with the keychain passphrase completes mutual TLS");

    assert_eq!(response.status, 200);
    assert!(
        server.saw_client_certificate.load(Ordering::SeqCst),
        "the server saw no client certificate"
    );
}

#[tokio::test]
async fn wrong_passphrase_names_the_file() {
    let server_ca = Authority::new("pustman test server CA");
    let client_ca = Authority::new("pustman test client CA");
    let server = start_server(&server_ca, Some(&client_ca)).await;
    let (certificate, key) = client_ca.issue(&["client.test"], ExtendedKeyUsagePurpose::ClientAuth);
    let directory = tempfile::tempdir().expect("a temp dir");
    let ca_bundle = write(directory.path(), "server-ca.pem", server_ca.pem());
    let path = write(
        directory.path(),
        "team-client.pfx",
        pfx(&certificate, &key, PASSPHRASE),
    );
    let secret = SecretRef::new("client-pfx");
    const WRONG: &str = "wrong-REDACTED-example";
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current())
        .with_secret_store(keychain_with(&secret, WRONG));

    let error = send(
        &transport,
        &server.url,
        settings(
            Some(ca_bundle),
            Some(ClientCertificateKind::Pfx {
                path,
                passphrase_secret: Some(secret),
            }),
        ),
    )
    .await
    .expect_err("a PFX that does not open never sends");

    let message = error.user_message();
    assert!(
        message.contains("team-client.pfx"),
        "the message does not name the file: {message}"
    );
    assert!(
        message.contains("wrong passphrase"),
        "the message does not name the cause: {message}"
    );
    for text in [message, error.to_string(), format!("{error:?}")] {
        assert!(!text.contains(WRONG), "the passphrase leaked: {text}");
        assert!(!text.contains(PASSPHRASE), "the passphrase leaked: {text}");
    }
    assert!(
        !server.saw_client_certificate.load(Ordering::SeqCst),
        "a send went out without the identity it was configured with"
    );
}

#[tokio::test]
async fn custom_ca_trusts_private_server() {
    let private_ca = Authority::new("pustman test private CA");
    let server = start_server(&private_ca, None).await;
    let directory = tempfile::tempdir().expect("a temp dir");
    let ca_bundle = write(directory.path(), "private-ca.pem", private_ca.pem());
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());

    let untrusted = send(&transport, &server.url, settings(None, None))
        .await
        .expect_err("a private CA is not trusted by the system roots alone");
    assert!(
        matches!(untrusted, TransportError::Tls { .. }),
        "without the bundle the failure is a TLS one: {untrusted:?}"
    );

    let response = send(&transport, &server.url, settings(Some(ca_bundle), None))
        .await
        .expect("the CA bundle makes the private server trusted");
    assert_eq!(response.status, 200);
    assert!(
        response
            .network
            .and_then(|network| network.tls)
            .is_some_and(|tls| tls.verification_enabled),
        "verification stayed on"
    );
}
