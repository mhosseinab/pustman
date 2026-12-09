//! Network settings (PRD REQ-HTTP-10, REQ-HTTP-11): the outgoing proxy, client certificates
//! per host and a custom CA bundle.
//!
//! These are plain serde types: nothing here reads a file, parses key material or touches
//! the keychain. Credentials — the proxy's username and password, a PFX passphrase — are
//! never stored in these types, only a [`SecretRef`] naming where the keychain keeps them,
//! so the settings file can be shared or committed without leaking one.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::path::PathBuf;

/// Names a secret held in the OS keychain. It is the name, never the value: resolving it
/// is the caller's job, at send time.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretRef(String);

impl SecretRef {
    /// Refer to the keychain entry called `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The keychain entry's name.
    pub fn name(&self) -> &str {
        &self.0
    }
}

/// The protocol spoken to a manual proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyScheme {
    Http,
    Https,
    Socks5,
}

/// Where requests go before they reach the server.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum ProxyMode {
    /// Use the operating system's proxy configuration.
    #[default]
    System,
    /// Use the proxy the user typed in.
    Manual {
        scheme: ProxyScheme,
        host: String,
        port: u16,
        /// The keychain entry holding the proxy's credentials, when it needs any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth_secret: Option<SecretRef>,
    },
    /// Connect directly.
    None,
}

/// A manual proxy's host is whatever the settings file holds, and a pasted
/// `user:password@proxy` would print its password: everything up to the last `@` is
/// redacted. The send path refuses such a host outright (`http_engine`'s proxy rules).
impl fmt::Debug for ProxyMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProxyMode::System => f.write_str("System"),
            ProxyMode::None => f.write_str("None"),
            ProxyMode::Manual {
                scheme,
                host,
                port,
                auth_secret,
            } => {
                let host = match host.rsplit_once('@') {
                    Some((_userinfo, host)) => format!("<redacted>@{host}"),
                    None => host.clone(),
                };
                f.debug_struct("Manual")
                    .field("scheme", scheme)
                    .field("host", &host)
                    .field("port", port)
                    .field("auth_secret", auth_secret)
                    .finish()
            }
        }
    }
}

/// The outgoing proxy and the hosts that skip it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "serde_json::Map<String, serde_json::Value>")]
pub struct ProxyConfig {
    #[serde(flatten)]
    pub mode: ProxyMode,
    /// `NO_PROXY` entries ([`ProxyConfig::matches_no_proxy`]). A host name matches an
    /// entry it equals or is a subdomain of, on a label boundary; a leading `.` or `*.` on
    /// an entry is optional. An IP address matches only an entry equal to it or a CIDR
    /// range holding it (`10.0.0.0/8`), never by label suffix, and IPv6 is written with
    /// or without brackets. `*` alone matches every host.
    #[serde(default)]
    pub no_proxy: Vec<String>,
}

/// A proxy section that only lists exceptions (`{"no_proxy": [...]}`) means the system
/// proxy minus those hosts, so an absent `mode` reads as `system`. A present but unknown
/// or malformed `mode` still fails, through [`ProxyMode`]'s own deserializer.
impl TryFrom<serde_json::Map<String, serde_json::Value>> for ProxyConfig {
    type Error = serde_json::Error;

    fn try_from(
        mut fields: serde_json::Map<String, serde_json::Value>,
    ) -> Result<Self, Self::Error> {
        let no_proxy = match fields.remove("no_proxy") {
            Some(value) => serde_json::from_value(value)?,
            None => Vec::new(),
        };
        fields
            .entry("mode")
            .or_insert_with(|| serde_json::Value::from("system"));
        let mode = serde_json::from_value(serde_json::Value::Object(fields))?;
        Ok(Self { mode, no_proxy })
    }
}

impl ProxyConfig {
    /// Whether `host` is listed in [`ProxyConfig::no_proxy`] and so connects directly.
    /// The one `NO_PROXY` rule set, used by the send path too: reqwest's own (hyper-util's
    /// matcher). An IP address matches an entry equal to it or a CIDR range holding it,
    /// never by label suffix (`0.0.1` is not a suffix of `10.0.0.1`); IPv6 compares with
    /// or without brackets. A name matches an entry it equals or is a subdomain of, on a
    /// label boundary, case-insensitively and ignoring a trailing `.`. A leading `.` or
    /// `*.` on an entry is optional, and `*` alone matches every host.
    pub fn matches_no_proxy(&self, host: &str) -> bool {
        let host = host.trim();
        let host = host.strip_suffix('.').unwrap_or(host);
        if host.is_empty() {
            return false;
        }
        let entries: Vec<String> = self
            .no_proxy
            .iter()
            .map(|entry| no_proxy_entry(entry))
            .filter(|entry| !entry.is_empty())
            .collect();
        if entries.is_empty() {
            return false;
        }
        // The matcher reads `*` as a domain pattern, which no IP literal meets; the
        // settings promise that `*` alone matches every host.
        if entries.iter().any(|entry| entry == "*") {
            return true;
        }
        // The matcher is asked through its only public door: one whose proxy is a
        // placeholder intercepts every host except the `no` list's. Nothing is
        // connected to; the placeholder is never used.
        let matcher = hyper_util::client::proxy::matcher::Matcher::builder()
            .all("http://no-proxy.invalid")
            .no(entries.join(","))
            .build();
        let probe = match strip_brackets(host).parse::<Ipv6Addr>() {
            Ok(address) => format!("http://[{address}]/"),
            Err(_) => format!("http://{host}/"),
        };
        match probe.parse::<hyper::Uri>() {
            Ok(probe) => matcher.intercept(&probe).is_none(),
            Err(_) => false,
        }
    }
}

/// One `no_proxy` entry in the form the matcher reads. The settings also accept
/// `*.example.com` (the matcher only knows `.example.com`), a trailing root `.` and a
/// bracketed IPv6 address.
fn no_proxy_entry(entry: &str) -> String {
    let entry = strip_brackets(entry.trim());
    let entry = entry.strip_suffix('.').unwrap_or(entry);
    match entry.strip_prefix("*.") {
        Some(domain) => format!(".{domain}"),
        None => entry.to_string(),
    }
}

/// `text` without the brackets around an IPv6 address in a URL (`[::1]` → `::1`).
fn strip_brackets(text: &str) -> &str {
    text.strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(text)
}

/// The file format of a client certificate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ClientCertificateKind {
    /// A PEM certificate chain and its private key, in two files.
    Pem {
        cert_path: PathBuf,
        key_path: PathBuf,
    },
    /// A PKCS#12 archive holding both. Its passphrase lives in the keychain.
    Pfx {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passphrase_secret: Option<SecretRef>,
    },
}

/// A client certificate presented to the hosts its pattern covers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCertificate {
    /// `api.example.com` covers that host alone; `*.example.com` covers exactly one label
    /// under it (`api.example.com`, not `a.b.example.com` nor `example.com` itself, RFC
    /// 6125 §6.4.3). A wildcard never covers an IP address. An optional `:port`
    /// (`api.example.com:8443`, `[::1]:8443`) narrows the pattern to that port, the
    /// scheme's default port included (`:443` covers `https://api.example.com`).
    pub host_pattern: String,
    #[serde(flatten)]
    pub kind: ClientCertificateKind,
}

impl ClientCertificate {
    /// Whether this certificate's pattern covers `host` (already normalized) on `port`:
    /// `Some(true)` exactly, `Some(false)` by its wildcard, `None` not at all. A pattern
    /// naming a port covers only a known port equal to it.
    fn covers(&self, host: &str, port: Option<u16>) -> Option<bool> {
        let (pattern, pattern_port) = split_port(&normalize_host(&self.host_pattern));
        if pattern_port.is_some() && pattern_port != port {
            return None;
        }
        Self::host_covers(&pattern, host)
    }

    fn host_covers(pattern: &str, host: &str) -> Option<bool> {
        match pattern.strip_prefix("*.") {
            Some(domain) => {
                if domain.is_empty() || strip_brackets(host).parse::<IpAddr>().is_ok() {
                    return None;
                }
                let covered = host
                    .strip_suffix(domain)
                    .and_then(|prefix| prefix.strip_suffix('.'))
                    .is_some_and(|label| !label.is_empty() && !label.contains('.'));
                covered.then_some(false)
            }
            None => (!pattern.is_empty() && pattern == host).then_some(true),
        }
    }
}

/// Every network setting (the `network` section of the settings file).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSettings {
    #[serde(default)]
    pub proxy: ProxyConfig,
    #[serde(default)]
    pub client_certificates: Vec<ClientCertificate>,
    /// Extra certificate authorities trusted on top of the system's, as a PEM file.
    #[serde(default)]
    pub ca_bundle_path: Option<PathBuf>,
}

impl NetworkSettings {
    /// The client certificate to present to `host`: the earliest listed whose pattern is
    /// exactly `host`, else the earliest whose wildcard covers it. A wildcard covers one
    /// label, so only one wildcard domain can cover a host and there is no deeper match
    /// to rank. The send path presents exactly this certificate.
    pub fn certificate_for(&self, host: &str) -> Option<&ClientCertificate> {
        self.certificate_for_address(host, None)
    }

    /// [`NetworkSettings::certificate_for`] for a connection to `host` on `port` (`None`
    /// when unknown): a pattern that names a port covers only that port. An exact host
    /// still wins over a wildcard; at the same exactness, a pattern naming the port wins
    /// over one that does not, then the earliest listed.
    pub fn certificate_for_address(
        &self,
        host: &str,
        port: Option<u16>,
    ) -> Option<&ClientCertificate> {
        let host = normalize_host(host);
        if host.is_empty() {
            return None;
        }
        let mut best: Option<((bool, bool), &ClientCertificate)> = None;
        for certificate in &self.client_certificates {
            let Some(exact) = certificate.covers(&host, port) else {
                continue;
            };
            let names_port = split_port(&normalize_host(&certificate.host_pattern))
                .1
                .is_some();
            let rank = (exact, names_port);
            if best.is_none_or(|(best_rank, _)| rank > best_rank) {
                best = Some((rank, certificate));
            }
        }
        best.map(|(_, certificate)| certificate)
    }
}

/// A host pattern and the port it names, if any: `host:443`, `[::1]:443`. A bare IPv6
/// address (`::1`) names no port: its colons are the address's own.
fn split_port(pattern: &str) -> (String, Option<u16>) {
    if let Some(rest) = pattern.strip_prefix('[')
        && let Some((address, after)) = rest.split_once(']')
    {
        let port = after.strip_prefix(':').and_then(|port| port.parse().ok());
        // Kept in brackets: the host compared against is a URL's, which brackets IPv6.
        return (format!("[{address}]"), port);
    }
    match pattern.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => match port.parse::<u16>() {
            Ok(port) => (host.to_string(), Some(port)),
            Err(_) => (pattern.to_string(), None),
        },
        _ => (pattern.to_string(), None),
    }
}

/// A host name as compared: trimmed, lowercase, without a trailing root `.`.
fn normalize_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

#[cfg(test)]
#[path = "network_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "network_debug_tests.rs"]
mod debug_tests;

#[cfg(test)]
#[path = "network_port_tests.rs"]
mod port_tests;
