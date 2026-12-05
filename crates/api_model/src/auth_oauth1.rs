//! OAuth 1.0 (RFC 5849) as plain data: the credentials and parameters a request is signed
//! with. Nothing here signs; `http_engine` does that at send time. `Debug` masks the
//! consumer secret, the token secret and any unmodelled field that may hold a key.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

use crate::MASK;
use crate::auth_extended::ExtendedKind;

/// The signature methods the engine can sign with (RFC 5849 §3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OAuth1SignatureMethod {
    HmacSha1,
    HmacSha256,
    Plaintext,
}

impl OAuth1SignatureMethod {
    const ALL: [OAuth1SignatureMethod; 3] = [
        OAuth1SignatureMethod::HmacSha1,
        OAuth1SignatureMethod::HmacSha256,
        OAuth1SignatureMethod::Plaintext,
    ];

    /// The `oauth_signature_method` value, as RFC 5849 and Postman spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            OAuth1SignatureMethod::HmacSha1 => "HMAC-SHA1",
            OAuth1SignatureMethod::HmacSha256 => "HMAC-SHA256",
            OAuth1SignatureMethod::Plaintext => "PLAINTEXT",
        }
    }

    /// Read a method name; `None` for one the engine cannot sign with (`RSA-SHA1`, …).
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|method| method.as_str().eq_ignore_ascii_case(name.trim()))
    }
}

/// Where the `oauth_*` parameters go on the wire (RFC 5849 §3.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuth1Placement {
    /// An `Authorization: OAuth …` header.
    #[default]
    Header,
    /// The URL's query string.
    Query,
    /// The form-encoded body. Postman's "Request Body / Request URL": a request whose body
    /// is not form-encoded cannot carry them there (§3.5.2) and falls back to the query.
    Body,
}

/// OAuth 1.0a. `signature_method` stays the text the user or file gave, so a method the
/// engine cannot sign with (`RSA-SHA1`) survives a round trip and is reported, not lost.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuth1Auth {
    pub consumer_key: String,
    pub consumer_secret: String,
    pub token: String,
    pub token_secret: String,
    pub signature_method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub realm: Option<String>,
    /// A fixed nonce; `None` generates one per send.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    /// A fixed timestamp; `None` uses the clock at send time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verifier: Option<String>,
    pub add_to: OAuth1Placement,
    /// Sign the body's hash as `oauth_body_hash`.
    pub include_body_hash: bool,
    /// Fields the model does not know. Serialized by `Auth`, after the typed fields and
    /// never over them (see `ExtendedKind::FIELDS`).
    #[serde(flatten, skip_serializing)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for OAuth1Auth {
    fn default() -> Self {
        Self {
            consumer_key: String::new(),
            consumer_secret: String::new(),
            token: String::new(),
            token_secret: String::new(),
            signature_method: OAuth1SignatureMethod::HmacSha1.as_str().to_owned(),
            realm: None,
            nonce: None,
            timestamp: None,
            version: "1.0".to_owned(),
            callback: None,
            verifier: None,
            add_to: OAuth1Placement::Header,
            include_body_hash: false,
            extra: BTreeMap::new(),
        }
    }
}

impl OAuth1Auth {
    /// The method to sign with, or `None` when the engine cannot sign with the one set.
    pub fn supported_signature_method(&self) -> Option<OAuth1SignatureMethod> {
        OAuth1SignatureMethod::parse(&self.signature_method)
    }
}

impl ExtendedKind for OAuth1Auth {
    const FIELDS: &'static [&'static str] = &[
        "consumer_key",
        "consumer_secret",
        "token",
        "token_secret",
        "signature_method",
        "realm",
        "nonce",
        "timestamp",
        "version",
        "callback",
        "verifier",
        "add_to",
        "include_body_hash",
    ];
    // Postman's RSA `privateKey` is deliberately absent: it is a credential.
    const HARMLESS_EXTRA: &'static [&'static str] =
        &["addEmptyParamsToSign", "disableHeaderEncoding"];

    fn extra(&self) -> &BTreeMap<String, serde_json::Value> {
        &self.extra
    }

    fn credentials_mut(&mut self) -> (Vec<&mut String>, &mut BTreeMap<String, serde_json::Value>) {
        (
            vec![&mut self.consumer_secret, &mut self.token_secret],
            &mut self.extra,
        )
    }

    fn identities_mut(&mut self) -> Vec<&mut String> {
        vec![&mut self.consumer_key, &mut self.token]
    }
}

fn masked(value: &str) -> &'static str {
    if value.is_empty() { "" } else { MASK }
}

impl fmt::Debug for OAuth1Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuth1Auth")
            .field("consumer_key", &self.consumer_key)
            .field("consumer_secret", &masked(&self.consumer_secret))
            .field("token", &self.token)
            .field("token_secret", &masked(&self.token_secret))
            .field("signature_method", &self.signature_method)
            .field("realm", &self.realm)
            .field("nonce", &self.nonce)
            .field("timestamp", &self.timestamp)
            .field("version", &self.version)
            .field("callback", &self.callback)
            .field("verifier", &self.verifier)
            .field("add_to", &self.add_to)
            .field("include_body_hash", &self.include_body_hash)
            // Keys only: an imported `privateKey` lives here.
            .field("extra", &self.extra.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[cfg(test)]
#[path = "auth_oauth1_tests.rs"]
mod tests;
