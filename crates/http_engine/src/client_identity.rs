//! Client certificates per host and a custom CA bundle (PRD REQ-HTTP-10).
//!
//! [`SendTls`] turns the network settings into the TLS material one hop's client is built
//! with ([`ClientTls`]): the client certificate configured for the hop's host — a PEM
//! certificate chain and key, or a PFX opened with its passphrase from the keychain — and
//! the CA bundle, trusted IN ADDITION to the system roots (reqwest's `tls_certs_merge`
//! hands it to the platform verifier as extra roots). Verification stays on unless the
//! request turned it off; then the bundle is not even read, since nothing would use it.
//!
//! - Every file and the keychain are read on tokio's blocking pool, never on an async
//!   worker or the thread driving the UI; PFX decryption (PBKDF2) runs there too.
//! - A failure names the FILE and the cause ("wrong passphrase", "not a PFX file") and
//!   nothing it held: the texts are fixed, never a parser's own message, which can quote
//!   a line of the file.
//! - Key material never reaches `Debug`: [`LoadedIdentity`] and [`ExtraRoots`] print their
//!   file only. A cached client is keyed by a SHA-256 fingerprint of what it was built
//!   with, so a replaced certificate or bundle builds a new client and the old one is
//!   evicted ([`ClientTls::supersedes`]); a rotated passphrase over the same key needs
//!   no new client. A certificate removed from the settings, or re-pointed at other
//!   files, evicts every client still holding its key ([`ClientTls::identity_configured`]).
//! - Verification off does not stop the configured client certificate: a server that
//!   asks for one gets it, since the host's pattern chose it and a test server with a
//!   self-signed certificate is exactly where both settings meet.
//! - Scope: this covers sends through [`crate::ReqwestTransport`]. The WebSocket and
//!   gRPC clients take the same settings in their own steps; all three share the one
//!   aws-lc-rs crypto provider.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use api_model::{ClientCertificate, ClientCertificateKind, NetworkSettings};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustls::pki_types::pem::{self, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use secrets::{SecretStore, SecretValue};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::TransportError;
use crate::proxy::{self, network_secret_key};
use crate::request::SendSettings;

/// The client certificate configured for `host` on an unknown port, if any:
/// [`NetworkSettings::certificate_for`], the one rule set the settings and the send path
/// share. A client certificate is only ever presented to a host its pattern covers under
/// RFC 6125 §6.4.3 — the wildcard is exactly one label, and never an IP address. The send
/// path asks by URL ([`certificate_for_url`]); this host-only form serves the tests.
#[cfg(test)]
pub(crate) fn certificate_for<'a>(
    network: &'a NetworkSettings,
    host: &str,
) -> Option<&'a ClientCertificate> {
    network.certificate_for(host)
}

/// The client certificate configured for `url`'s host and port, if any:
/// [`NetworkSettings::certificate_for_address`] with the URL's port, the scheme's default
/// when it names none, so a pattern naming a port covers that port only.
pub(crate) fn certificate_for_url<'a>(
    network: &'a NetworkSettings,
    url: &Url,
) -> Option<&'a ClientCertificate> {
    network.certificate_for_address(url.host_str()?, url.port_or_known_default())
}

/// The TLS material one client is built with: part of the client cache key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ClientTls {
    identity: Option<LoadedIdentity>,
    roots: Option<ExtraRoots>,
}

impl ClientTls {
    /// Configure `builder` with this identity and these extra roots.
    pub(crate) fn apply(&self, mut builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        if let Some(roots) = &self.roots {
            // Merged with the system roots, never replacing them (REQ-HTTP-10).
            builder = builder.tls_certs_merge(roots.certificates.iter().cloned());
        }
        if let Some(identity) = &self.identity {
            builder = builder.identity(identity.identity.clone());
        }
        builder
    }

    /// Whether this client's certificate is still one `network` lists, from the same
    /// files and keychain entry. A client whose certificate was removed or re-pointed
    /// must not stay cached: it holds the private key for the rest of the process.
    pub(crate) fn identity_configured(&self, network: &NetworkSettings) -> bool {
        self.identity.as_ref().is_none_or(|identity| {
            network
                .client_certificates
                .iter()
                .any(|certificate| certificate.kind == identity.source)
        })
    }

    /// Whether a client built with `self` makes one cached with `other` obsolete: the
    /// same certificate or bundle file, now with different contents (a replaced file, a
    /// rotated passphrase). The old client still holds the old private key, so it goes.
    pub(crate) fn supersedes(&self, other: &ClientTls) -> bool {
        let identity_replaced = match (&self.identity, &other.identity) {
            (Some(new), Some(old)) => {
                new.source == old.source && new.fingerprint != old.fingerprint
            }
            _ => false,
        };
        let roots_replaced = match (&self.roots, &other.roots) {
            (Some(new), Some(old)) => new.path == old.path && new.fingerprint != old.fingerprint,
            _ => false,
        };
        identity_replaced || roots_replaced
    }
}

/// A client certificate and its key, ready for reqwest.
#[derive(Clone)]
pub(crate) struct LoadedIdentity {
    /// The settings entry it was loaded from: which files, which keychain entry.
    source: ClientCertificateKind,
    identity: reqwest::Identity,
    /// SHA-256 of the certificate chain and key, as handed to reqwest.
    fingerprint: [u8; 32],
}

impl PartialEq for LoadedIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.fingerprint == other.fingerprint
    }
}

impl Eq for LoadedIdentity {}

impl std::hash::Hash for LoadedIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.fingerprint.hash(state);
    }
}

impl fmt::Debug for LoadedIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadedIdentity")
            .field("file", &source_file(&self.source).display())
            .finish_non_exhaustive()
    }
}

/// The certificate authorities of the CA bundle, ready for reqwest.
#[derive(Clone)]
pub(crate) struct ExtraRoots {
    path: PathBuf,
    certificates: Vec<reqwest::Certificate>,
    /// SHA-256 of the bundle file.
    fingerprint: [u8; 32],
}

impl PartialEq for ExtraRoots {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.fingerprint == other.fingerprint
    }
}

impl Eq for ExtraRoots {}

impl std::hash::Hash for ExtraRoots {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.path.hash(state);
        self.fingerprint.hash(state);
    }
}

impl fmt::Debug for ExtraRoots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtraRoots")
            .field("file", &self.path.display())
            .field("certificates", &self.certificates.len())
            .finish_non_exhaustive()
    }
}

/// The TLS material of one send, loaded at the first hop that needs it and reused by
/// the rest of the chain: each file and keychain entry is read once per send, so a
/// change applies to the next send.
pub(crate) struct SendTls {
    secret_store: Option<Arc<dyn SecretStore>>,
    identities: Vec<LoadedIdentity>,
    roots: Option<ExtraRoots>,
}

impl SendTls {
    pub(crate) fn new(secret_store: Option<Arc<dyn SecretStore>>) -> Self {
        Self {
            secret_store,
            identities: Vec::new(),
            roots: None,
        }
    }

    /// The TLS material of a hop to `url`. An https hop gets the client certificate
    /// configured for ITS host — a redirect to another host never carries the first
    /// host's certificate — and the CA bundle while verification is on. A plain-http hop
    /// has none, unless it goes through an HTTPS proxy: the TLS session is then the
    /// proxy's own, so it gets the CA bundle (a corporate proxy's CA is what the bundle
    /// is for) and never a client certificate.
    ///
    /// # Errors
    ///
    /// [`TransportError::Io`] naming the file when a certificate, key, PFX or bundle
    /// cannot be read or used. The send never goes out without the configured identity.
    pub(crate) async fn for_hop(
        &mut self,
        settings: &SendSettings,
        url: &Url,
    ) -> Result<ClientTls, TransportError> {
        if url.scheme() != "https" {
            let through_https_proxy =
                proxy::proxy_used(settings, url).is_some_and(|label| label.starts_with("https://"));
            let roots = if through_https_proxy {
                self.verified_roots(settings).await?
            } else {
                None
            };
            return Ok(ClientTls {
                identity: None,
                roots,
            });
        }
        let certificate = certificate_for_url(&settings.network, url);
        let identity = match certificate {
            Some(certificate) => {
                refuse_https_proxy(settings, url)?;
                Some(self.identity(certificate).await?)
            }
            None => None,
        };
        let roots = self.verified_roots(settings).await?;
        Ok(ClientTls { identity, roots })
    }

    /// The CA bundle, while verification is on: nothing reads it otherwise.
    async fn verified_roots(
        &mut self,
        settings: &SendSettings,
    ) -> Result<Option<ExtraRoots>, TransportError> {
        match (&settings.network.ca_bundle_path, settings.verify_tls) {
            (Some(path), true) => Ok(Some(self.roots(path).await?)),
            _ => Ok(None),
        }
    }

    async fn identity(
        &mut self,
        certificate: &ClientCertificate,
    ) -> Result<LoadedIdentity, TransportError> {
        if let Some(loaded) = self
            .identities
            .iter()
            .find(|loaded| loaded.source == certificate.kind)
        {
            return Ok(loaded.clone());
        }
        let kind = certificate.kind.clone();
        let file = source_file(&kind).to_path_buf();
        let store = self.secret_store.clone();
        let loaded = blocking(&file, move || load_identity(kind, store.as_deref())).await?;
        self.identities.push(loaded.clone());
        Ok(loaded)
    }

    async fn roots(&mut self, path: &Path) -> Result<ExtraRoots, TransportError> {
        if let Some(roots) = self.roots.as_ref().filter(|roots| roots.path == path) {
            return Ok(roots.clone());
        }
        let owned = path.to_path_buf();
        let roots = blocking(path, move || load_roots(owned)).await?;
        self.roots = Some(roots.clone());
        Ok(roots)
    }
}

/// reqwest builds the TLS session to an HTTPS proxy from the same configuration as the
/// one to the server, client certificate included: a proxy that asks for one would get
/// the certificate configured for the server. A certificate is only ever presented to
/// the hosts its pattern names, so that combination is refused; an HTTP or SOCKS5
/// proxy only tunnels, and the handshake stays between this client and the server.
pub(crate) fn refuse_https_proxy(settings: &SendSettings, url: &Url) -> Result<(), TransportError> {
    match proxy::proxy_used(settings, url) {
        Some(label) if label.starts_with("https://") => Err(TransportError::Proxy {
            reason: format!(
                "A client certificate is configured for this host, and it is never sent \
                 through the HTTPS proxy at {label}. Use an HTTP or SOCKS5 proxy, or bypass \
                 the proxy for this host."
            ),
        }),
        _ => Ok(()),
    }
}

/// Run `load` on tokio's blocking pool: file reads, keychain IPC and PBKDF2.
pub(crate) async fn blocking<T: Send + 'static>(
    file: &Path,
    load: impl FnOnce() -> Result<T, TransportError> + Send + 'static,
) -> Result<T, TransportError> {
    tokio::task::spawn_blocking(load)
        .await
        .map_err(|_join_error| failure(file, "loading it was interrupted"))?
}

/// The file a client certificate is named by in messages.
pub(crate) fn source_file(kind: &ClientCertificateKind) -> &Path {
    match kind {
        ClientCertificateKind::Pem { cert_path, .. } => cert_path,
        ClientCertificateKind::Pfx { path, .. } => path,
    }
}

/// A failure that names `file` and `cause`, and nothing the file held.
fn failure(file: &Path, cause: &str) -> TransportError {
    TransportError::Io {
        detail: format!("TLS file `{}`: {cause}.", file.display()),
    }
}

fn read(file: &Path) -> Result<Vec<u8>, TransportError> {
    std::fs::read(file).map_err(|error| read_failure(file, &error))
}

fn read_failure(file: &Path, error: &std::io::Error) -> TransportError {
    match error.kind() {
        std::io::ErrorKind::NotFound => failure(file, "file not found"),
        std::io::ErrorKind::PermissionDenied => failure(file, "permission denied"),
        _ => failure(file, "could not be read"),
    }
}

/// [`read`], refusing a file longer than `limit` bytes without reading past it.
fn read_at_most(file: &Path, limit: u64) -> Result<Vec<u8>, TransportError> {
    use std::io::Read as _;
    let opened = std::fs::File::open(file).map_err(|error| read_failure(file, &error))?;
    let mut bytes = Vec::new();
    opened
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| read_failure(file, &error))?;
    if u64::try_from(bytes.len()).is_ok_and(|len| len <= limit) {
        Ok(bytes)
    } else {
        Err(failure(file, "the file is too large to be a PFX file"))
    }
}

fn load_identity(
    kind: ClientCertificateKind,
    store: Option<&dyn SecretStore>,
) -> Result<LoadedIdentity, TransportError> {
    let (certificates, key) = load_identity_der(&kind, store)?;
    let file = source_file(&kind);
    let key_file = key_file(&kind);
    let pem = identity_pem(&certificates, &key, key_file)?;
    let fingerprint = Sha256::digest(&pem).into();
    let identity = reqwest::Identity::from_pem(&pem)
        .map_err(|_error| failure(file, "could not be used as a client certificate"))?;
    Ok(LoadedIdentity {
        source: kind,
        identity,
        fingerprint,
    })
}

/// The file a key problem is named by: the key file of a PEM pair, the PFX itself.
fn key_file(kind: &ClientCertificateKind) -> &Path {
    match kind {
        ClientCertificateKind::Pem { key_path, .. } => key_path,
        ClientCertificateKind::Pfx { path, .. } => path,
    }
}

/// The certificate chain and the private key `kind` names, checked to belong together.
/// Blocking: reads files and the keychain.
pub(crate) fn load_identity_der(
    kind: &ClientCertificateKind,
    store: Option<&dyn SecretStore>,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), TransportError> {
    let (certificates, key, key_file) = match kind {
        ClientCertificateKind::Pem {
            cert_path,
            key_path,
        } => {
            let (certificates, key) = read_pem_identity(cert_path, key_path)?;
            (certificates, key, key_path.as_path())
        }
        ClientCertificateKind::Pfx {
            path,
            passphrase_secret,
        } => {
            let passphrase = match passphrase_secret {
                Some(secret) => Some(read_passphrase(path, store, secret)?),
                None => None,
            };
            let passphrase = passphrase.as_ref().map_or("", SecretValue::expose);
            let (certificates, key) = read_pfx(path, passphrase)?;
            (certificates, key, path.as_path())
        }
    };
    check_key_matches(&certificates, &key, key_file)?;
    Ok((certificates, key))
}

/// The certificate chain from `cert_path` and the first private key in `key_path`.
/// Sections of other kinds (`EC PARAMETERS`, comments) are skipped, not refused.
fn read_pem_identity(
    cert_path: &Path,
    key_path: &Path,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), TransportError> {
    let certificate_bytes = read(cert_path)?;
    let key_bytes = read(key_path)?;
    let certificates = CertificateDer::pem_slice_iter(&certificate_bytes)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_error| failure(cert_path, "not a PEM certificate file"))?;
    if certificates.is_empty() {
        return Err(failure(cert_path, "no certificate found"));
    }
    let key = PrivateKeyDer::from_pem_slice(&key_bytes).map_err(|error| match error {
        pem::Error::NoItemsFound if contains(&key_bytes, b"ENCRYPTED PRIVATE KEY") => failure(
            key_path,
            "the private key is encrypted; use a PFX file with its passphrase in the keychain",
        ),
        pem::Error::NoItemsFound => failure(key_path, "no private key found"),
        _ => failure(key_path, "not a PEM private key file"),
    })?;
    Ok((certificates, key))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// The PFX passphrase `secret` names, from the keychain.
fn read_passphrase(
    file: &Path,
    store: Option<&dyn SecretStore>,
    secret: &api_model::SecretRef,
) -> Result<SecretValue, TransportError> {
    let store =
        store.ok_or_else(|| failure(file, "no keychain is available for its passphrase"))?;
    let key = network_secret_key(secret)
        .map_err(|_error| failure(file, "its passphrase entry is not a valid keychain name"))?;
    store.get(&key).map_err(|error| match error {
        secrets::SecretError::NotFound { .. } => {
            failure(file, "its passphrase is not in the keychain")
        }
        _ => failure(file, "its passphrase could not be read from the keychain"),
    })
}

/// The largest PFX file read. One holds a key and its chain — kilobytes — so anything
/// past this is not one, and is neither read into memory nor handed to the parser.
const MAX_PFX_LEN: u64 = 1024 * 1024;

/// The certificate chain and PKCS#8 key inside the PFX at `path`.
fn read_pfx(
    path: &Path,
    passphrase: &str,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), TransportError> {
    use p12_keystore::error::Error;
    let bytes = read_at_most(path, MAX_PFX_LEN)?;
    let keystore = p12_keystore::KeyStore::from_pkcs12(
        &bytes,
        passphrase,
        p12_keystore::Pkcs12ImportPolicy::Strict,
    )
    .map_err(|error| {
        let cause = match error {
            // A MAC that does not verify, or (without a MAC) contents that do not
            // decrypt to valid padding: the passphrase is not this file's.
            Error::MacError(_) | Error::UnpadError => "wrong passphrase",
            Error::DerError(_) | Error::InvalidVersion | Error::UnsupportedContentType => {
                "not a PFX file"
            }
            _ => "the PFX file uses an unsupported format or algorithm",
        };
        failure(path, cause)
    })?;
    let Some((_alias, chain)) = keystore.private_key_chain() else {
        return Err(failure(
            path,
            "the PFX file holds no private key with its certificate",
        ));
    };
    let certificates: Vec<CertificateDer<'static>> = chain
        .certs()
        .iter()
        .map(|certificate| CertificateDer::from(certificate.as_der().to_vec()))
        .collect();
    if certificates.is_empty() {
        return Err(failure(path, "the PFX file holds no certificate"));
    }
    let key = PrivateKeyDer::Pkcs8(chain.key().as_der().to_vec().into());
    Ok((certificates, key))
}

/// Refuse a key that does not belong to the leaf certificate here, where the file can
/// be named, rather than as an anonymous client-build failure.
fn check_key_matches(
    certificates: &[CertificateDer<'static>],
    key: &PrivateKeyDer<'static>,
    key_file: &Path,
) -> Result<(), TransportError> {
    // The provider reqwest itself builds its TLS config with.
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    match rustls::sign::CertifiedKey::from_der(certificates.to_vec(), key.clone_key(), &provider) {
        Ok(_) => Ok(()),
        Err(rustls::Error::InconsistentKeys(_)) => Err(failure(
            key_file,
            "the private key does not match the certificate",
        )),
        Err(_) => Err(failure(key_file, "the private key type is not supported")),
    }
}

/// The chain and key as the PEM text `reqwest::Identity::from_pem` reads — the only
/// form reqwest's rustls backend takes an identity in.
fn identity_pem(
    certificates: &[CertificateDer<'static>],
    key: &PrivateKeyDer<'static>,
    key_file: &Path,
) -> Result<Vec<u8>, TransportError> {
    let key_label = match key {
        PrivateKeyDer::Pkcs8(_) => "PRIVATE KEY",
        PrivateKeyDer::Pkcs1(_) => "RSA PRIVATE KEY",
        PrivateKeyDer::Sec1(_) => "EC PRIVATE KEY",
        _ => return Err(failure(key_file, "the private key type is not supported")),
    };
    let mut pem = Vec::new();
    for certificate in certificates {
        pem_section(&mut pem, "CERTIFICATE", certificate.as_ref());
    }
    pem_section(&mut pem, key_label, key.secret_der());
    Ok(pem)
}

/// One RFC 7468 section: base64 (the `base64` crate) in 64-column lines.
fn pem_section(out: &mut Vec<u8>, label: &str, der: &[u8]) {
    let encoded = STANDARD.encode(der);
    out.extend_from_slice(format!("-----BEGIN {label}-----\n").as_bytes());
    for line in encoded.as_bytes().chunks(64) {
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out.extend_from_slice(format!("-----END {label}-----\n").as_bytes());
}

/// The certificate authorities in the PEM bundle at `path`.
fn load_roots(path: PathBuf) -> Result<ExtraRoots, TransportError> {
    let (bytes, ders) = load_root_ders(&path)?;
    let certificates = ders
        .iter()
        .map(|der| reqwest::Certificate::from_der(der.as_ref()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_error| failure(&path, "a certificate in the bundle could not be read"))?;
    Ok(ExtraRoots {
        fingerprint: Sha256::digest(&bytes).into(),
        path,
        certificates,
    })
}

/// The bundle file's bytes and the certificate authorities in it, each checked to be
/// usable as one. Blocking: reads the file.
pub(crate) fn load_root_ders(
    path: &Path,
) -> Result<(Vec<u8>, Vec<CertificateDer<'static>>), TransportError> {
    let path = path.to_path_buf();
    let bytes = read(&path)?;
    let ders = CertificateDer::pem_slice_iter(&bytes)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_error| failure(&path, "not a PEM certificate bundle"))?;
    if ders.is_empty() {
        return Err(failure(&path, "no certificate found"));
    }
    // Checked here so a bad entry names the bundle, instead of failing the client build.
    let mut store = rustls::RootCertStore::empty();
    let (_added, ignored) = store.add_parsable_certificates(ders.iter().cloned());
    if ignored > 0 {
        return Err(failure(
            &path,
            "a certificate in the bundle cannot be used as a certificate authority",
        ));
    }
    Ok((bytes, ders))
}

// `pub(crate)`: `client_identity_edge_tests` builds on its servers and keys.
#[cfg(test)]
#[path = "client_identity_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "client_identity_removal_tests.rs"]
mod removal_tests;

#[cfg(test)]
#[path = "client_identity_proxy_roots_tests.rs"]
mod proxy_roots_tests;

#[cfg(test)]
#[path = "client_identity_pfx_size_tests.rs"]
mod pfx_size_tests;
