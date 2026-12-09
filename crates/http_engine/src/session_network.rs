//! The network settings of §5.1 (REQ-HTTP-10/11) for session protocols that open their own
//! socket — WebSocket, Socket.IO — instead of sending through reqwest.
//!
//! The rules are the send path's own, not copies: the route comes from [`proxy::route`]
//! (bypass, loopback, `NO_PROXY`, mode), the proxy credentials from the keychain through
//! [`proxy::read_credentials`], the client certificate from the one per-host lookup and
//! loader in `client_identity`, and the CA bundle is merged with the platform roots, as
//! reqwest's `tls_certs_merge` does. A client certificate is never sent through an HTTPS
//! proxy, the same refusal the send path makes.
//!
//! - [`dial`] opens the TCP stream to the server: directly, through an HTTP proxy's
//!   `CONNECT` tunnel or through SOCKS5 (the proxy resolves the server's name). An HTTPS
//!   proxy is refused for sessions: tunnelling TLS inside TLS is not supported here yet.
//! - [`tls_config`] builds the rustls client configuration for a `wss://` or `https://`
//!   server. Must run on a tokio runtime: files and the keychain are read on its
//!   blocking pool.

use std::fmt;
use std::sync::Arc;

use hyper::Uri;
use hyper::header::HeaderValue;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::connect::proxy::{SocksV5, Tunnel};
use hyper_util::client::proxy::matcher::Matcher;
use hyper_util::rt::TokioIo;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use secrets::SecretStore;
use tokio::net::TcpStream;
use tower_service::Service;
use url::Url;

use crate::client_identity::{
    blocking, certificate_for, load_identity_der, load_root_ders, refuse_https_proxy,
    source_file,
};
use crate::error::TransportError;
use crate::proxy::{self, Route};
use crate::request::SendSettings;
use crate::request_auth::basic_credentials;

/// `url` with a WebSocket scheme mapped to its HTTP twin (`ws` → `http`, `wss` →
/// `https`), the form the proxy rules and the system proxy matcher read.
fn http_twin(url: &Url) -> Url {
    let mut twin = url.clone();
    let scheme = match url.scheme() {
        "ws" => "http",
        "wss" => "https",
        _ => return twin,
    };
    // `ws`/`wss` and `http`/`https` are all special schemes, so the switch is allowed.
    if twin.set_scheme(scheme).is_err() {
        log::debug!("a session URL kept its scheme for proxy matching");
    }
    twin
}

/// Open the TCP stream to `url`'s server under `settings`' proxy rules.
///
/// # Errors
///
/// [`TransportError::Proxy`] when the proxy is unusable for a session (HTTPS), refuses
/// the tunnel or its credentials cannot be read; [`TransportError::Dns`] or
/// [`TransportError::Connect`] when the server (or, proxied, the proxy) is unreachable.
pub async fn dial(
    settings: &SendSettings,
    url: &Url,
    secret_store: Option<Arc<dyn SecretStore>>,
) -> Result<TcpStream, TransportError> {
    let url = http_twin(url);
    let host = url
        .host_str()
        .ok_or_else(|| TransportError::InvalidUrl {
            url: crate::url_for_display(url.as_str()),
        })?
        .to_string();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| TransportError::InvalidUrl {
            url: crate::url_for_display(url.as_str()),
        })?;
    let route = proxy::route(settings, &url)?;
    let target = format!("http://{}:{port}", url_host(&url, &host));
    let target = target
        .parse::<Uri>()
        .map_err(|_| TransportError::InvalidUrl {
            url: crate::url_for_display(url.as_str()),
        })?;
    let result = match &route {
        Route::Direct => direct(&host, port).await,
        Route::Manual(endpoint) => {
            let credentials = match &settings.network.proxy.mode {
                api_model::ProxyMode::Manual {
                    auth_secret: Some(secret),
                    ..
                } => Some(proxy::read_credentials(secret_store, secret).await?),
                _ => None,
            };
            let credentials = credentials.map(|credentials| {
                (
                    credentials.username.expose().to_string(),
                    credentials.password.expose().to_string(),
                )
            });
            through(
                endpoint.scheme(),
                &endpoint.wire_url(),
                credentials,
                target,
                &endpoint.label(),
            )
            .await
        }
        Route::System => match system_proxy(&url)? {
            None => direct(&host, port).await,
            Some(system) => {
                through(
                    system.scheme,
                    &system.uri,
                    system.credentials,
                    target,
                    &system.label,
                )
                .await
            }
        },
    };
    result.map_err(|error| proxy::attribute_failure(error, &route, &url))
}

/// The host as it goes into an authority: IPv6 in brackets.
fn url_host(url: &Url, host: &str) -> String {
    match url.host() {
        Some(url::Host::Ipv6(address)) => format!("[{address}]"),
        _ => host.to_string(),
    }
}

async fn direct(host: &str, port: u16) -> Result<TcpStream, TransportError> {
    TcpStream::connect((host, port))
        .await
        .map_err(|error| connect_failure(&error, host, port))
}

fn connect_failure(error: &std::io::Error, host: &str, port: u16) -> TransportError {
    // tokio reports a failed name lookup as an `Other`/`Uncategorized` error whose text
    // names the resolver; anything that reached a socket has a specific kind.
    match error.kind() {
        std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::TimedOut
        | std::io::ErrorKind::HostUnreachable
        | std::io::ErrorKind::NetworkUnreachable
        | std::io::ErrorKind::AddrNotAvailable => TransportError::Connect {
            address: format!("{host}:{port}"),
        },
        _ => TransportError::Dns {
            host: host.to_string(),
        },
    }
}

/// The system proxy the environment names for `url`, with its credentials.
struct SystemProxy {
    scheme: api_model::ProxyScheme,
    uri: String,
    label: String,
    credentials: Option<(String, String)>,
}

/// The system proxy for `url`, or `None` when the environment sends it directly.
///
/// # Errors
///
/// [`TransportError::Proxy`] when the proxy's scheme is none a session can speak.
fn system_proxy(url: &Url) -> Result<Option<SystemProxy>, TransportError> {
    let Some(target) = url.as_str().parse::<Uri>().ok() else {
        return Ok(None);
    };
    let Some(intercept) = Matcher::from_system().intercept(&target) else {
        return Ok(None);
    };
    let proxy = intercept.uri();
    let (Some(scheme_text), Some(host)) = (proxy.scheme_str(), proxy.host()) else {
        return Ok(None);
    };
    let label = match proxy.port_u16() {
        Some(port) => format!("{scheme_text}://{host}:{port}"),
        None => format!("{scheme_text}://{host}"),
    };
    let scheme = system_proxy_scheme(scheme_text, &label)?;
    let credentials = intercept
        .raw_auth()
        .map(|(user, password)| (user.to_string(), password.to_string()));
    Ok(Some(SystemProxy {
        scheme,
        uri: proxy.to_string(),
        label,
        credentials,
    }))
}

/// The protocol a system proxy named `scheme://…` speaks. SOCKS5 is spoken only to a
/// `socks5` or `socks5h` proxy (the proxy resolves the server's name either way); any
/// other scheme — `socks4`, a typo — is refused by name rather than spoken to as SOCKS5.
fn system_proxy_scheme(
    scheme: &str,
    label: &str,
) -> Result<api_model::ProxyScheme, TransportError> {
    match scheme.to_ascii_lowercase().as_str() {
        "http" => Ok(api_model::ProxyScheme::Http),
        "https" => Ok(api_model::ProxyScheme::Https),
        "socks5" | "socks5h" => Ok(api_model::ProxyScheme::Socks5),
        _ => Err(TransportError::Proxy {
            reason: format!(
                "The system proxy at {label} uses a scheme WebSocket and gRPC sessions do not \
                 support. Use an HTTP or SOCKS5 proxy, or bypass the proxy for this host."
            ),
        }),
    }
}

/// Why an HTTP proxy's `CONNECT` tunnel failed, by category and never with the
/// credentials sent. hyper-util does not export its tunnel error type, so the category
/// is read from that error's fixed `Display` text.
fn tunnel_failure(description: &str, label: &str) -> TransportError {
    let reason = if description.ends_with("proxy authorization required") {
        format!(
            "The proxy at {label} asked for credentials (HTTP 407) and did not accept what \
             was sent. Check the proxy user name and password."
        )
    } else if description.ends_with("failed to create underlying connection") {
        format!("Could not connect to the proxy at {label}.")
    } else {
        format!("The proxy at {label} refused to open a tunnel to the server.")
    };
    TransportError::Proxy { reason }
}

async fn through(
    scheme: api_model::ProxyScheme,
    proxy_uri: &str,
    credentials: Option<(String, String)>,
    target: Uri,
    label: &str,
) -> Result<TcpStream, TransportError> {
    let unusable = |reason: String| TransportError::Proxy { reason };
    let proxy_uri = proxy_uri
        .parse::<Uri>()
        .map_err(|_| unusable(format!("The proxy address {label} is not valid.")))?;
    let mut connector = HttpConnector::new();
    connector.enforce_http(false);
    let stream = match scheme {
        api_model::ProxyScheme::Https => {
            return Err(unusable(format!(
                "WebSocket sessions cannot go through the HTTPS proxy at {label} yet. Use an \
                 HTTP or SOCKS5 proxy, or bypass the proxy for this host."
            )));
        }
        api_model::ProxyScheme::Http => {
            let mut tunnel = Tunnel::new(proxy_uri, connector);
            if let Some((user, password)) = credentials {
                let value = HeaderValue::from_str(&format!(
                    "Basic {}",
                    basic_credentials(&user, &password)
                ))
                .map_err(|_| {
                    unusable("The proxy credentials cannot be sent in a header.".to_string())
                })?;
                tunnel = tunnel.with_auth(value);
            }
            tunnel
                .call(target)
                .await
                .map_err(|error| tunnel_failure(&error.to_string(), label))?
        }
        api_model::ProxyScheme::Socks5 => {
            // The proxy resolves the server's name: no DNS query for it leaves this machine.
            let mut socks = SocksV5::new(proxy_uri, connector).local_dns(false);
            if let Some((user, password)) = credentials {
                socks = socks.with_auth(user, password);
            }
            socks.call(target).await.map_err(|_error| {
                unusable(format!(
                    "The SOCKS5 proxy at {label} refused to connect to the server."
                ))
            })?
        }
    };
    Ok(TokioIo::into_inner(stream))
}

/// The rustls configuration for a TLS session to `url`'s server: the platform roots plus
/// the CA bundle while verification is on, no verification at all when the request
/// turned it off (the UI flags that), and the client certificate configured for the host.
///
/// # Errors
///
/// [`TransportError::Io`] naming the file when a certificate, key, PFX or bundle cannot be
/// used; [`TransportError::Proxy`] when a client certificate would go through an HTTPS
/// proxy; [`TransportError::Tls`] when the platform verifier cannot be set up.
pub async fn tls_config(
    settings: &SendSettings,
    url: &Url,
    secret_store: Option<Arc<dyn SecretStore>>,
) -> Result<Arc<rustls::ClientConfig>, TransportError> {
    let url = http_twin(url);
    let provider = CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    let tls_failure = |_error: rustls::Error| TransportError::Tls {
        reason: "The TLS settings could not be set up.".to_string(),
    };
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(tls_failure)?;
    let builder = if settings.verify_tls {
        let extra_roots = match &settings.network.ca_bundle_path {
            Some(path) => {
                let owned = path.clone();
                blocking(path, move || load_root_ders(&owned)).await?.1
            }
            None => Vec::new(),
        };
        let verifier =
            rustls_platform_verifier::Verifier::new_with_extra_roots(extra_roots, provider)
                .map_err(tls_failure)?;
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerification(provider)))
    };
    let certificate = url
        .host_str()
        .and_then(|host| certificate_for(&settings.network, host));
    let mut config = match certificate {
        Some(certificate) => {
            refuse_https_proxy(settings, &url)?;
            let kind = certificate.kind.clone();
            let file = source_file(&kind).to_path_buf();
            let (chain, key) = blocking(&file, move || {
                load_identity_der(&kind, secret_store.as_deref())
            })
            .await?;
            builder
                .with_client_auth_cert(chain, key)
                .map_err(tls_failure)?
        }
        None => builder.with_no_client_auth(),
    };
    // A WebSocket upgrade is an HTTP/1.1 request.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Accepts any server certificate, still checking that the handshake was signed by it:
/// the per-request "verification off" setting, which the UI flags visibly.
struct NoVerification(Arc<CryptoProvider>);

impl fmt::Debug for NoVerification {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NoVerification")
    }
}

impl ServerCertVerifier for NoVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
#[path = "session_network_tests.rs"]
mod tests;
