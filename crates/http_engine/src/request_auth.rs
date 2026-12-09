//! Applying the effective auth to a request before it goes on the wire (PRD REQ-MODEL-01,
//! REQ-HTTP-06).
//!
//! No IO and no logging, because every value this adds is a credential (AGENTS.md ›
//! Security). The one outside input is the clock an AWS signature is dated with.

use std::time::SystemTime;

use api_model::{ApiKeyLocation, Auth, EffectiveAuth, effective_auth};
use base64::Engine;

use crate::auth_pipeline;
use crate::request::{Header, ResolvedRequest};

/// What [`apply_auth`] did to the request, so the caller can tell the user.
///
/// `prepare` turns [`AppliedAuth::Unsupported`] into a user-visible "auth type
/// not supported yet" outcome instead of sending silently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppliedAuth {
    /// The effective auth is explicit no-auth: no credentials were added.
    None,
    /// Basic, Bearer, API key, AWS Signature or JWT Bearer credentials were added to the
    /// request — or, for OAuth 2.0, `HttpClient` adds the stored token before the send (or
    /// fails it) — or, for Digest,
    /// the credentials are ready to answer the server's challenge: Digest adds nothing
    /// before a 401 asks for it (RFC 7616 §3.3), and `HttpClient` answers that once.
    Applied,
    /// Nothing was applied: the auth kind is outside the subset. `kind` is only the
    /// raw value's `"type"` string — the raw object can hold credentials, so it is
    /// never carried, logged or reported.
    Unsupported { kind: String },
    /// Nothing was applied: the configured auth needs a field that resolved to empty.
    /// `kind` is the auth kind and `missing` names the empty field — both static
    /// strings, never a field value. the `prepare` surfaces this to the user like
    /// [`AppliedAuth::Unsupported`]: no silent send.
    Incomplete {
        kind: &'static str,
        missing: &'static str,
    },
}

/// Apply the auth a send ends up using to `resolved`'s headers and query, reporting
/// what happened in [`AppliedAuth`].
///
/// `own` is the request's auth; `ancestors` are its parents' auths ordered nearest
/// first (folder → … → collection). [`Auth::Inherit`] walks that chain and the first
/// concrete kind wins (`api_model::effective_auth`), [`Auth::None`] stops it with no
/// credentials, and a kind outside the subset adds nothing and comes back as
/// [`AppliedAuth::Unsupported`] — the caller (the `prepare`) turns that into a
/// user-visible "auth type not supported yet" outcome rather than a silent send.
/// Field values go through `resolve` so `{{variables}}` work before anything reaches
/// the wire.
///
/// AWS Signature v4 signs at the current time and JWT Bearer signs a token
/// (`auth_pipeline`); Digest adds nothing until the server's challenge
/// (`Prepared::digest`).
pub fn apply_auth(
    resolved: &mut ResolvedRequest,
    own: &Auth,
    ancestors: &[&Auth],
    resolve: impl Fn(&str) -> String,
) -> AppliedAuth {
    apply_auth_at(
        resolved,
        own,
        ancestors,
        resolve,
        SystemTime::now(),
        &mut Vec::new(),
    )
}

/// [`apply_auth`] signing at `now`, pushing every credential the signing kinds put on the
/// wire — a signature, a token, and the keys behind them — to `wire_secrets`, which
/// `prepare` registers for redaction. Basic, Bearer, API key and Digest push nothing:
/// `prepare` registers theirs from the resolved fields.
pub(crate) fn apply_auth_at(
    resolved: &mut ResolvedRequest,
    own: &Auth,
    ancestors: &[&Auth],
    resolve: impl Fn(&str) -> String,
    now: SystemTime,
    wire_secrets: &mut Vec<String>,
) -> AppliedAuth {
    let before = resolved.headers.clone();
    let applied = apply_effective_auth(resolved, own, ancestors, resolve, now, wire_secrets);
    record_auth_header_names(resolved, &before);
    applied
}

/// Note in `resolved.auth_header_names` every header the auth added or rewrote, found by
/// comparing against the headers it had `before`. A diff rather than bookkeeping at each
/// `set_header` call, so a signer that writes its headers itself (SigV4, OAuth 1.0) is
/// covered too. `Authorization` is left out: `keep_authorization` rules it.
fn record_auth_header_names(resolved: &mut ResolvedRequest, before: &[Header]) {
    for header in &resolved.headers {
        let added = !before.contains(header);
        let known = resolved
            .auth_header_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&header.name));
        if added && !known && !header.name.eq_ignore_ascii_case("authorization") {
            resolved.auth_header_names.push(header.name.clone());
        }
    }
}

fn apply_effective_auth(
    resolved: &mut ResolvedRequest,
    own: &Auth,
    ancestors: &[&Auth],
    resolve: impl Fn(&str) -> String,
    now: SystemTime,
    wire_secrets: &mut Vec<String>,
) -> AppliedAuth {
    let chain: Vec<&Auth> = std::iter::once(own)
        .chain(ancestors.iter().copied())
        .collect();
    let (effective, _source) = effective_auth(&chain);
    match effective {
        // Explicit "no auth": the request goes out as the user built it.
        EffectiveAuth::None => AppliedAuth::None,
        EffectiveAuth::AwsSigV4(aws) => {
            auth_pipeline::apply_sigv4(resolved, &aws, &resolve, now, wire_secrets)
        }
        EffectiveAuth::JwtBearer(jwt) => {
            auth_pipeline::apply_jwt(resolved, &jwt, &resolve, wire_secrets)
        }
        EffectiveAuth::OAuth1(oauth1) => {
            auth_pipeline::apply_oauth1(resolved, &oauth1, &resolve, now, wire_secrets)
        }
        // Nothing goes on the request here: the token lives in the keychain, and
        // `HttpClient` reads it — refreshing it when it is about to expire — and sets
        // `Authorization` just before the send (`oauth2_tokens`), or fails the send with
        // the reason. As for Digest, `Applied` means "the send will carry it".
        EffectiveAuth::OAuth2(_) => AppliedAuth::Applied,
        // A kind this milestone does not model: nothing is applied, and only the kind
        // name is reported — the raw object can hold credentials.
        EffectiveAuth::Unsupported(raw) => AppliedAuth::Unsupported {
            kind: raw
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
        },
        EffectiveAuth::Basic { username, password } => {
            let username = resolved_field(&resolve, username);
            let password = resolved_field(&resolve, password);
            // RFC 7617 allows an empty username or password — only both empty means
            // `Basic Og==` would carry no usable credential.
            if let Some(incomplete) =
                incomplete_when_empty("basic", "username", &[&username, &password])
            {
                return incomplete;
            }
            // RFC 7617 §2: the user-id cannot contain a colon — the server splits the
            // credential at the first one, so it would read another username.
            if username.contains(':') {
                return AppliedAuth::Unsupported {
                    kind: "Basic auth with a colon in the username".to_string(),
                };
            }
            set_header(
                resolved,
                "Authorization",
                format!("Basic {}", basic_credentials(&username, &password)),
            );
            AppliedAuth::Applied
        }
        // Nothing goes on the wire before the server's challenge: the credentials wait
        // in `Prepared::digest` (built by `prepare`) for the 401 that asks for them.
        EffectiveAuth::Digest {
            username, password, ..
        } => {
            let username = resolve(&username);
            let password = resolve(&password);
            match incomplete_when_empty("digest", "username", &[&username, &password]) {
                Some(incomplete) => incomplete,
                None => AppliedAuth::Applied,
            }
        }
        EffectiveAuth::Bearer { token } => {
            let token = resolved_field(&resolve, token);
            if let Some(incomplete) = incomplete_when_empty("bearer", "token", &[&token]) {
                return incomplete;
            }
            set_header(resolved, "Authorization", format!("Bearer {token}"));
            AppliedAuth::Applied
        }
        EffectiveAuth::ApiKey {
            key,
            value,
            location,
        } => {
            let name = resolved_field(&resolve, key);
            // Nothing to place the value under: a nameless header or query pair is
            // unreadable on the other side.
            if let Some(incomplete) = incomplete_when_empty("api key", "key name", &[&name]) {
                return incomplete;
            }
            let value = resolved_field(&resolve, value);
            // An empty header or `X-Key=` carries no credential either.
            if let Some(incomplete) = incomplete_when_empty("api key", "key value", &[&value]) {
                return incomplete;
            }
            // A missing placement is the header, Postman's default for an API key.
            match location.unwrap_or(ApiKeyLocation::Header) {
                ApiKeyLocation::Header => set_header(resolved, &name, value),
                // A pair of the same name already in the URL is replaced, as the
                // header placement replaces its header: `api_key=old&api_key=new`
                // leaves the server to pick one.
                ApiKeyLocation::Query => replace_query_pair(&mut resolved.url, &name, &value),
            }
            AppliedAuth::Applied
        }
    }
}

/// Set `name=value` in `url`'s query: every pair already named `name` goes, the other
/// pairs keep their order and their encoding, and the new pair goes last.
fn replace_query_pair(url: &mut url::Url, name: &str, value: &str) {
    let kept: Vec<&str> = url
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or_default();
            url::form_urlencoded::parse(key.as_bytes())
                .next()
                .is_none_or(|(decoded, _)| decoded != name)
        })
        .collect();
    let mut query = kept.join("&");
    let appended: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair(name, value)
        .finish();
    if !query.is_empty() {
        query.push('&');
    }
    query.push_str(&appended);
    url.set_query(Some(&query));
}

/// One auth field, resolved: an absent field is an empty value, and only present text
/// goes through `resolve`.
fn resolved_field(resolve: &impl Fn(&str) -> String, field: Option<String>) -> String {
    field.as_deref().map(resolve).unwrap_or_default()
}

/// The `Basic` credential the `Authorization` header carries: `base64(user:pass)`
/// (RFC 7617). One implementation, shared with `prepare`: a server that echoes request
/// headers returns exactly this string, so `prepare` registers it among the send's
/// secrets and the echo is masked everywhere the send is redacted.
pub(crate) fn basic_credentials(username: &str, password: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"))
}

/// The shared "a configured field resolved to empty" check behind every
/// [`AppliedAuth::Incomplete`]: when every credential field the auth needs (`fields`)
/// resolved to empty, no usable credential reaches the wire, so nothing is applied
/// and `missing` names the reported field — never a field value.
fn incomplete_when_empty(
    kind: &'static str,
    missing: &'static str,
    fields: &[&str],
) -> Option<AppliedAuth> {
    fields
        .iter()
        .all(|field| field.trim().is_empty())
        .then_some(AppliedAuth::Incomplete { kind, missing })
}

/// Put `name: value` in the headers, replacing what the request carried under that name:
/// one field per name, since a second `Authorization` is not valid HTTP. The position of
/// the field the request already had is kept.
pub(crate) fn set_header(resolved: &mut ResolvedRequest, name: &str, value: String) {
    let mut placed = false;
    resolved.headers.retain_mut(|header| {
        if !header.name.eq_ignore_ascii_case(name) {
            return true;
        }
        if placed {
            return false;
        }
        header.name = name.to_string();
        header.value.clone_from(&value);
        placed = true;
        true
    });
    if !placed {
        resolved.headers.push(Header::new(name, value));
    }
}

#[cfg(test)]
#[path = "request_auth_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "request_auth_whitespace_tests.rs"]
mod whitespace_tests;

#[cfg(test)]
#[path = "request_auth_precedence_tests.rs"]
mod precedence_tests;

#[cfg(test)]
#[path = "request_auth_placement_tests.rs"]
mod placement_tests;
