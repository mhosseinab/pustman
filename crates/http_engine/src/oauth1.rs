//! OAuth 1.0 request signing (RFC 5849): HMAC-SHA1, HMAC-SHA256 and PLAINTEXT, with the
//! `oauth_*` parameters placed in the `Authorization` header, the query or a form body.
//!
//! Signing runs on a request whose `{{variables}}` are already resolved, so the signature
//! covers what goes on the wire. The nonce and timestamp are inputs ([`Freshness`]) so
//! tests can pin them; [`Freshness::generate`] draws them from the CSPRNG and the clock.
//!
//! Pure and silent: no IO and no logging. [`OAuth1Signature`]'s `Debug` prints no value,
//! and no [`OAuth1Error`] carries one.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use api_model::{OAuth1Auth, OAuth1Placement, OAuth1SignatureMethod};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use url::form_urlencoded;

use crate::request::{RequestBody, ResolvedRequest};
use crate::request_auth::set_header;

/// RFC 5849 §3.6: everything but the unreserved characters is percent-encoded.
const RFC3986_RESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";
/// Random bytes behind a generated nonce.
const NONCE_BYTES: usize = 16;

/// Why a request could not be signed. Field names only, never a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OAuth1Error {
    /// A required field is empty; names the field.
    MissingField(&'static str),
    /// The signature method is not one the engine signs with (`RSA-SHA1`, …).
    UnsupportedMethod,
    /// A body hash was asked for, but the body is a file or form-data.
    BodyNotHashable,
    /// The URL or the form body already carries `oauth_*` parameters: they would be
    /// signed as ordinary ones and then sent a second time beside the auth's own.
    ExistingOAuthParams,
}

/// The per-send values that keep a signature from being replayed (RFC 5849 §3.3).
#[derive(Clone, PartialEq, Eq)]
pub struct Freshness {
    pub nonce: String,
    pub timestamp: String,
}

impl Freshness {
    /// The auth's fixed nonce and timestamp where set; otherwise a random nonce and the
    /// seconds since the epoch at `now`.
    pub fn generate(auth: &OAuth1Auth, now: SystemTime) -> Self {
        let nonce = auth
            .nonce
            .clone()
            .filter(|nonce| !nonce.is_empty())
            .unwrap_or_else(|| {
                let mut bytes = [0u8; NONCE_BYTES];
                rand::fill(&mut bytes);
                URL_SAFE_NO_PAD.encode(bytes)
            });
        let timestamp = auth
            .timestamp
            .clone()
            .filter(|timestamp| !timestamp.is_empty())
            .unwrap_or_else(|| {
                now.duration_since(UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_secs())
                    .unwrap_or_default()
                    .to_string()
            });
        Self { nonce, timestamp }
    }
}

impl fmt::Debug for Freshness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Freshness").finish_non_exhaustive()
    }
}

/// What signing put on the wire.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuth1Signature {
    /// The `oauth_signature` value, before transport encoding.
    pub signature: String,
    /// The `Authorization` header value, when the parameters went in the header.
    pub header: Option<String>,
}

impl OAuth1Signature {
    /// Every credential this signature put on the wire, for redaction.
    pub fn secret_values(&self) -> Vec<&str> {
        let mut values = vec![self.signature.as_str()];
        values.extend(self.header.as_deref());
        values
    }
}

impl fmt::Debug for OAuth1Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuth1Signature").finish_non_exhaustive()
    }
}

/// Sign `request` with `auth` and place the `oauth_*` parameters where `auth.add_to`
/// says. A request whose body is not form-encoded cannot carry them in the body
/// (RFC 5849 §3.5.2) and gets them in the query instead.
///
/// # Errors
///
/// [`OAuth1Error`] when a field is missing, the method is unsupported or a body hash
/// cannot be computed; the request is then left untouched.
pub fn sign(
    auth: &OAuth1Auth,
    request: &mut ResolvedRequest,
    freshness: &Freshness,
) -> Result<OAuth1Signature, OAuth1Error> {
    let method = auth
        .supported_signature_method()
        .ok_or(OAuth1Error::UnsupportedMethod)?;
    if auth.consumer_key.is_empty() {
        return Err(OAuth1Error::MissingField("consumer key"));
    }
    let form_body = form_body(request);
    let is_oauth = |name: &str| name.starts_with("oauth_");
    let in_query = request.url.query_pairs().any(|(name, _)| is_oauth(&name));
    let in_body = form_body.as_deref().is_some_and(|body| {
        form_urlencoded::parse(body.as_bytes()).any(|(name, _)| is_oauth(&name))
    });
    if in_query || in_body {
        return Err(OAuth1Error::ExistingOAuthParams);
    }

    let mut oauth_params = vec![
        ("oauth_consumer_key", auth.consumer_key.clone()),
        ("oauth_nonce", freshness.nonce.clone()),
        ("oauth_signature_method", method.as_str().to_string()),
        ("oauth_timestamp", freshness.timestamp.clone()),
    ];
    let optional = [
        ("oauth_token", Some(&auth.token)),
        ("oauth_version", Some(&auth.version)),
        ("oauth_callback", auth.callback.as_ref()),
        ("oauth_verifier", auth.verifier.as_ref()),
    ];
    for (name, value) in optional {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            oauth_params.push((name, value.clone()));
        }
    }
    if auth.include_body_hash && form_body.is_none() {
        oauth_params.push(("oauth_body_hash", body_hash(method, &request.body)?));
    }

    let mut signed: Vec<(String, String)> = request
        .url
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    if let Some(body) = &form_body {
        signed.extend(
            form_urlencoded::parse(body.as_bytes())
                .map(|(name, value)| (name.into_owned(), value.into_owned())),
        );
    }
    signed.extend(
        oauth_params
            .iter()
            .map(|(name, value)| ((*name).to_string(), value.clone())),
    );

    let base = signature_base_string(request, &signed);
    let key = format!(
        "{}&{}",
        encode(&auth.consumer_secret),
        encode(&auth.token_secret)
    );
    let signature = match method {
        OAuth1SignatureMethod::HmacSha1 => hmac_base64::<Hmac<Sha1>>(&key, &base),
        OAuth1SignatureMethod::HmacSha256 => hmac_base64::<Hmac<Sha256>>(&key, &base),
        OAuth1SignatureMethod::Plaintext => Some(key),
    }
    .ok_or(OAuth1Error::UnsupportedMethod)?;
    oauth_params.push(("oauth_signature", signature.clone()));

    let placement = match auth.add_to {
        OAuth1Placement::Body if form_body.is_none() => OAuth1Placement::Query,
        placement => placement,
    };
    let header = match placement {
        OAuth1Placement::Header => {
            let mut fields = Vec::new();
            if let Some(realm) = auth.realm.as_deref().filter(|realm| !realm.is_empty()) {
                fields.push(format!("realm=\"{}\"", encode(realm)));
            }
            fields.extend(
                oauth_params
                    .iter()
                    .map(|(name, value)| format!("{name}=\"{}\"", encode(value))),
            );
            let value = format!("OAuth {}", fields.join(", "));
            set_header(request, "Authorization", value.clone());
            Some(value)
        }
        OAuth1Placement::Query => {
            let mut query = request.url.query().unwrap_or_default().to_string();
            append_encoded(&mut query, &oauth_params);
            request.url.set_query(Some(&query));
            None
        }
        OAuth1Placement::Body => {
            let mut body = form_body.unwrap_or_default();
            append_encoded(&mut body, &oauth_params);
            request.body = RequestBody::Bytes(body.into_bytes());
            request.auth_in_body = true;
            None
        }
    };
    Ok(OAuth1Signature { signature, header })
}

/// RFC 5849 §3.4.1: method, base URI and normalized parameters, each encoded.
fn signature_base_string(request: &ResolvedRequest, params: &[(String, String)]) -> String {
    let mut base_uri = request.url.clone();
    base_uri.set_query(None);
    base_uri.set_fragment(None);
    // Userinfo is not part of the base URI (§3.4.1.2); clearing it cannot fail for a
    // URL that has a host, and one without a host has no userinfo either.
    if base_uri.set_username("").is_err() || base_uri.set_password(None).is_err() {
        base_uri = request.url.clone();
        base_uri.set_query(None);
        base_uri.set_fragment(None);
    }
    let mut encoded: Vec<(String, String)> = params
        .iter()
        .map(|(name, value)| (encode(name), encode(value)))
        .collect();
    encoded.sort();
    let normalized = encoded
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    format!(
        "{}&{}&{}",
        request.method.to_string().to_ascii_uppercase(),
        encode(base_uri.as_str()),
        encode(&normalized)
    )
}

/// The body text when the request is form-encoded with a byte body (RFC 5849 §3.4.1.3.1).
fn form_body(request: &ResolvedRequest) -> Option<String> {
    let RequestBody::Bytes(bytes) = &request.body else {
        return None;
    };
    let is_form = request
        .headers
        .iter()
        .chain(&request.auto_headers)
        .find(|header| header.name.eq_ignore_ascii_case("content-type"))
        .is_some_and(|header| {
            header
                .value
                .split(';')
                .next()
                .is_some_and(|media| media.trim().eq_ignore_ascii_case(FORM_CONTENT_TYPE))
        });
    if !is_form {
        return None;
    }
    String::from_utf8(bytes.clone()).ok()
}

/// `oauth_body_hash`: the body's digest, base64. SHA-256 for HMAC-SHA256, SHA-1 otherwise.
fn body_hash(method: OAuth1SignatureMethod, body: &RequestBody) -> Result<String, OAuth1Error> {
    let bytes: &[u8] = match body {
        RequestBody::None => &[],
        RequestBody::Bytes(bytes) => bytes,
        RequestBody::File(_) | RequestBody::Multipart(_) => {
            return Err(OAuth1Error::BodyNotHashable);
        }
    };
    Ok(match method {
        OAuth1SignatureMethod::HmacSha256 => STANDARD.encode(Sha256::digest(bytes)),
        OAuth1SignatureMethod::HmacSha1 | OAuth1SignatureMethod::Plaintext => {
            STANDARD.encode(Sha1::digest(bytes))
        }
    })
}

fn hmac_base64<M: Mac + hmac::digest::KeyInit>(key: &str, base: &str) -> Option<String> {
    let mut mac = <M as Mac>::new_from_slice(key.as_bytes()).ok()?;
    mac.update(base.as_bytes());
    Some(STANDARD.encode(mac.finalize().into_bytes()))
}

fn append_encoded(target: &mut String, params: &[(&str, String)]) {
    for (name, value) in params {
        if !target.is_empty() {
            target.push('&');
        }
        target.push_str(&encode(name));
        target.push('=');
        target.push_str(&encode(value));
    }
}

/// RFC 5849 §3.6 percent-encoding.
pub fn encode(value: &str) -> String {
    utf8_percent_encode(value, RFC3986_RESERVED).to_string()
}

#[cfg(test)]
#[path = "oauth1_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "oauth1_existing_params_tests.rs"]
mod existing_params_tests;
