//! Where a send goes before it reaches the server (PRD REQ-HTTP-11): the system proxy, a
//! manual HTTP/HTTPS/SOCKS5 proxy with its credentials in the keychain, or none.
//!
//! The decision is made per hop, from the hop's own URL ([`route`]): a loopback host,
//! the per-request bypass and the `NO_PROXY` list send it directly, and otherwise the
//! configured mode decides. [`crate::ReqwestTransport`] keeps one client per route, so a redirect into or
//! out of a `NO_PROXY` host switches clients instead of riding the first hop's proxy.
//!
//! - `NO_PROXY` matching is [`ProxyConfig::matches_no_proxy`], which is reqwest's own —
//!   hyper-util's proxy matcher, which reqwest builds every proxy on — so an entry means
//!   in the settings, here and to reqwest the same thing: IP
//!   literals match exactly or by CIDR, never by label suffix, and IPv6 hosts compare
//!   without brackets.
//! - The system proxy is reqwest's own system proxy (the environment's
//!   `HTTP(S)_PROXY`/`ALL_PROXY`/`NO_PROXY`); the settings' `no_proxy` list applies on
//!   top of it.
//! - A manual proxy's credentials come from the keychain only, never from the host the
//!   user typed: a host carrying `user:password@` is refused ([`ProxyEndpoint::new`]).
//!   Nothing in this module prints them: [`ProxyCredentials`]' `Debug` is redacted and
//!   the only text about a proxy is [`ProxyEndpoint::label`] — `scheme://host:port`.

use std::fmt;
use std::net::Ipv6Addr;
use std::sync::Arc;

use api_model::{ProxyConfig, ProxyMode, ProxyScheme, SecretRef};
use hyper_util::client::proxy::matcher::Matcher;
use secrets::{SecretError, SecretKey, SecretStore, SecretValue};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::TransportError;
use crate::request::SendSettings;

/// The keychain "workspace" the network settings' secrets live under: they belong to the
/// app's settings, not to any one workspace.
pub const NETWORK_SECRET_WORKSPACE: &str = "app-settings";

/// The keychain scope of the network settings' secrets.
pub const NETWORK_SECRET_SCOPE: &str = "network";

/// The keychain key a network setting's [`SecretRef`] names — the proxy credentials, a
/// PFX passphrase. Whoever writes the secret (the command palette) and the transport
/// that reads it both go through here.
///
/// # Errors
///
/// [`SecretError::InvalidKey`] when the name cannot be a keychain entry (empty, or NUL).
pub fn network_secret_key(secret: &SecretRef) -> Result<SecretKey, SecretError> {
    SecretKey::new(
        NETWORK_SECRET_WORKSPACE,
        NETWORK_SECRET_SCOPE,
        secret.name(),
    )
}

/// Which proxy one hop goes through.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Route {
    /// Straight to the server.
    Direct,
    /// Through reqwest's system proxy, which may still send it directly.
    System,
    /// Through the proxy the user configured.
    Manual(ProxyEndpoint),
}

/// The hop to `url` under `settings`: the bypass and the `NO_PROXY` list first, then the
/// proxy mode.
///
/// # Errors
///
/// [`TransportError::Proxy`] when the manual proxy's host is not a plain host.
pub(crate) fn route(settings: &SendSettings, url: &Url) -> Result<Route, TransportError> {
    let proxy = &settings.network.proxy;
    if settings.proxy_bypass || is_loopback(url) || is_no_proxy_host(proxy, url) {
        return Ok(Route::Direct);
    }
    match &proxy.mode {
        ProxyMode::None => Ok(Route::Direct),
        ProxyMode::System => Ok(Route::System),
        ProxyMode::Manual {
            scheme, host, port, ..
        } => ProxyEndpoint::new(*scheme, host, *port).map(Route::Manual),
    }
}

/// The proxy a send to `url` goes through, as `scheme://host:port` — what the Console
/// names (REQ-HTTP-11). `None` when it goes direct, or when the configured proxy is not
/// usable (the send then fails with [`TransportError::Proxy`] itself).
pub fn proxy_used(settings: &SendSettings, url: &Url) -> Option<String> {
    match route(settings, url).ok()? {
        Route::Direct => None,
        Route::Manual(endpoint) => Some(endpoint.label()),
        Route::System => system_proxy_label(url),
    }
}

/// Whether `url` names this machine: `127.0.0.0/8`, `::1` (also IPv4-mapped), or
/// `localhost` and its subdomains (RFC 6761 §6.3). Loopback traffic never goes through a
/// proxy, configured or from the environment: a plain-http request to it is allowed
/// (an OAuth redirect or token endpoint on loopback) on the premise that it never leaves
/// the machine, and an environment `HTTP_PROXY` without `NO_PROXY=localhost` would
/// otherwise carry it to the proxy.
fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => {
            address.is_loopback()
                || address
                    .to_ipv4_mapped()
                    .is_some_and(|mapped| mapped.is_loopback())
        }
        Some(url::Host::Domain(domain)) => {
            let domain = domain.strip_suffix('.').unwrap_or(domain);
            domain.eq_ignore_ascii_case("localhost")
                || domain.to_ascii_lowercase().ends_with(".localhost")
        }
        None => false,
    }
}

/// Whether `url`'s host is on the settings' `no_proxy` list: [`ProxyConfig::matches_no_proxy`],
/// the one rule set the settings and the send path share.
fn is_no_proxy_host(proxy: &ProxyConfig, url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| proxy.matches_no_proxy(host))
}

/// The system proxy reqwest would use for `url`, as `scheme://host:port`. Asks the same
/// matcher reqwest's system proxy is built from (hyper-util's `from_system`), so the
/// Console names the proxy reqwest picks. The proxy's own userinfo is never part of it.
fn system_proxy_label(url: &Url) -> Option<String> {
    let target = url.as_str().parse::<hyper::Uri>().ok()?;
    let intercept = Matcher::from_system().intercept(&target)?;
    let proxy = intercept.uri();
    let scheme = proxy.scheme_str()?;
    let host = proxy.host()?;
    Some(match proxy.port_u16() {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

/// A manual proxy's address: scheme, host and port, and nothing else.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ProxyEndpoint {
    scheme: ProxyScheme,
    /// The host as it goes into a URL: a domain, an IPv4 address or a bracketed IPv6.
    host: String,
    port: u16,
}

impl ProxyEndpoint {
    /// The proxy at `host:port`.
    ///
    /// # Errors
    ///
    /// [`TransportError::Proxy`] when `host` is not a plain host name or IP address — a
    /// URL, a path, or a `user:password@` prefix. Credentials typed there would bypass
    /// the keychain, so they are refused rather than stripped, and the reason never
    /// quotes the host: it may hold a password.
    pub(crate) fn new(scheme: ProxyScheme, host: &str, port: u16) -> Result<Self, TransportError> {
        let host = host.trim();
        let parsed = match host.parse::<Ipv6Addr>() {
            Ok(address) => Ok(url::Host::Ipv6(address)),
            Err(_) => url::Host::parse(host),
        };
        let host = match parsed {
            Ok(url::Host::Domain(domain)) if !domain.is_empty() => domain,
            Ok(url::Host::Ipv4(address)) => address.to_string(),
            Ok(url::Host::Ipv6(address)) => format!("[{address}]"),
            _ => {
                return Err(TransportError::Proxy {
                    reason: "The proxy host must be a host name or an IP address alone, \
                             without a scheme, path, user name or password."
                        .to_string(),
                });
            }
        };
        if port == 0 {
            return Err(TransportError::Proxy {
                reason: "The proxy port must be between 1 and 65535.".to_string(),
            });
        }
        Ok(Self { scheme, host, port })
    }

    pub(crate) fn scheme(&self) -> ProxyScheme {
        self.scheme
    }

    /// `scheme://host:port`: what the Console and error messages name.
    pub(crate) fn label(&self) -> String {
        let scheme = match self.scheme {
            ProxyScheme::Http => "http",
            ProxyScheme::Https => "https",
            ProxyScheme::Socks5 => "socks5",
        };
        format!("{scheme}://{}:{}", self.host, self.port)
    }

    /// The proxy URL reqwest connects to. SOCKS5 goes as `socks5h`: the proxy resolves
    /// the server's name, so no DNS query for it leaves this machine.
    pub(crate) fn wire_url(&self) -> String {
        let scheme = match self.scheme {
            ProxyScheme::Http => "http",
            ProxyScheme::Https => "https",
            ProxyScheme::Socks5 => "socks5h",
        };
        format!("{scheme}://{}:{}", self.host, self.port)
    }
}

/// A manual proxy's user name and password, read from the keychain for one send.
///
/// The keychain entry holds `username:password`, split at the first `:` as HTTP Basic
/// does (RFC 7617); an entry without one is a password with an empty user name.
/// Equality and hashing go by a SHA-256 fingerprint, so a client cached for these
/// credentials is found again — and a changed password builds a new one — without the
/// cache key carrying text a `Debug` could print.
#[derive(Clone)]
pub(crate) struct ProxyCredentials {
    pub(crate) username: SecretValue,
    pub(crate) password: SecretValue,
    fingerprint: [u8; 32],
}

impl ProxyCredentials {
    fn from_secret(value: &SecretValue) -> Self {
        let text = value.expose();
        let (username, password) = text.split_once(':').unwrap_or(("", text));
        let fingerprint = Sha256::digest(text.as_bytes()).into();
        Self {
            username: SecretValue::new(username),
            password: SecretValue::new(password),
            fingerprint,
        }
    }
}

impl PartialEq for ProxyCredentials {
    fn eq(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint
    }
}

impl Eq for ProxyCredentials {}

impl std::hash::Hash for ProxyCredentials {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.fingerprint.hash(state);
    }
}

impl fmt::Debug for ProxyCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProxyCredentials(<redacted>)")
    }
}

/// Read the credentials `secret` names from `store`, off the async threads: a keychain
/// read is blocking IPC.
///
/// # Errors
///
/// [`TransportError::Proxy`] when there is no keychain, or the entry is not set or not
/// readable. A proxy that asked for credentials never gets a send without them.
pub(crate) async fn read_credentials(
    store: Option<Arc<dyn SecretStore>>,
    secret: &SecretRef,
) -> Result<ProxyCredentials, TransportError> {
    let unreadable = |cause: String| TransportError::Proxy {
        reason: format!("Could not read the proxy credentials: {cause}."),
    };
    let Some(store) = store else {
        return Err(unreadable("no keychain is available".to_string()));
    };
    let key = network_secret_key(secret).map_err(|error| unreadable(error.to_string()))?;
    let value = tokio::task::spawn_blocking(move || store.get(&key))
        .await
        .map_err(|_| unreadable("the keychain read was interrupted".to_string()))?
        .map_err(|error| unreadable(error.to_string()))?;
    Ok(ProxyCredentials::from_secret(&value))
}

/// How the client of one route reaches the network: the [`Route`], with a manual
/// proxy's credentials resolved.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ClientProxy {
    Direct,
    System,
    Manual {
        endpoint: ProxyEndpoint,
        credentials: Option<ProxyCredentials>,
    },
}

impl ClientProxy {
    /// Configure `builder` for this proxy.
    ///
    /// # Errors
    ///
    /// [`TransportError::Proxy`] when reqwest refuses the proxy address.
    pub(crate) fn apply(
        &self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, TransportError> {
        match self {
            // Without `.no_proxy()` reqwest would still apply the environment's proxy.
            ClientProxy::Direct => Ok(builder.no_proxy()),
            // reqwest's default is its system proxy.
            ClientProxy::System => Ok(builder),
            ClientProxy::Manual {
                endpoint,
                credentials,
            } => {
                // reqwest's `Debug` of a proxy prints its URL, credentials included:
                // the proxy is handed to the builder and never formatted.
                let proxy = reqwest::Proxy::all(endpoint.wire_url()).map_err(|_| {
                    TransportError::Proxy {
                        reason: format!("The proxy address {} is not valid.", endpoint.label()),
                    }
                })?;
                let proxy = match credentials {
                    Some(credentials) => proxy.basic_auth(
                        &escape_percent(credentials.username.expose()),
                        &escape_percent(credentials.password.expose()),
                    ),
                    None => proxy,
                };
                Ok(builder.proxy(proxy))
            }
        }
    }
}

/// `text` with every `%` written as `%25`. `reqwest::Proxy::basic_auth` stores the
/// credentials as the proxy URL's userinfo, whose percent-encode set leaves `%` alone,
/// and hyper-util percent-decodes that userinfo for the Basic header and for SOCKS5: a
/// literal `p%41ss` would go out as `pAss`. Every other character the userinfo set
/// encodes round-trips already; `%` is the one that does not.
fn escape_percent(text: &str) -> String {
    text.replace('%', "%25")
}

impl ClientProxy {
    /// Whether a client for `self` makes one cached for `other` obsolete: the same
    /// manual proxy, with different credentials. The old client still holds the old
    /// password in plaintext, so it is evicted rather than kept beside the new one.
    pub(crate) fn supersedes(&self, other: &ClientProxy) -> bool {
        match (self, other) {
            (
                ClientProxy::Manual {
                    endpoint,
                    credentials,
                },
                ClientProxy::Manual {
                    endpoint: other_endpoint,
                    credentials: other_credentials,
                },
            ) => endpoint == other_endpoint && credentials != other_credentials,
            _ => false,
        }
    }
}

/// A hop's failure as the user should read it: a connect or DNS failure on a proxied
/// hop is the proxy's — the server was never dialled directly — so it names the proxy
/// instead of the server.
pub(crate) fn attribute_failure(error: TransportError, route: &Route, url: &Url) -> TransportError {
    let label = match route {
        Route::Direct => None,
        Route::Manual(endpoint) => Some(endpoint.label()),
        Route::System => system_proxy_label(url),
    };
    match (error, label) {
        (TransportError::Connect { .. } | TransportError::Dns { .. }, Some(label)) => {
            TransportError::Proxy {
                reason: format!("Could not connect through the proxy at {label}."),
            }
        }
        (error, _) => error,
    }
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
