//! Applying the signing auth kinds — AWS Signature v4 and JWT Bearer — on the send path
//! (PRD REQ-HTTP-06). `request_auth::apply_auth` dispatches here.
//!
//! Order: `prepare` resolves every `{{variable}}` (the auth's fields included) and swaps in
//! a GraphQL body first, so a signature covers the bytes that are actually sent. Signing is
//! the last change to the request's headers; the body mode's `auto_headers` listed after it
//! are not signed (`sigv4`'s rule). The secret key, the session token, the signature, the
//! JWT, its prefixed header value and its key are returned to `prepare` for `secrets_used`,
//! so History, the Console and error reports mask them.
//!
//! `x-amz-content-sha256` is managed by the signer: a value the user typed under that name
//! is replaced. Turn on [`AwsSigV4Auth::unsigned_payload`] to send
//! `UNSIGNED-PAYLOAD`; it is also what a file or form-data body needs.
//!
//! Redirects: the transport carries `Authorization` across a hop only when
//! `keep_authorization` is on, so every kind here turns it off for its send. The other
//! headers an auth adds (SigV4's `X-Amz-*` and `x-amz-content-sha256`, an API key's) are
//! recorded in `ResolvedRequest::auth_header_names` by `request_auth`, and the transport
//! drops them on a hop to another origin; a same-origin hop keeps them. A JWT
//! sent as a query parameter does not follow either: a hop goes to the `Location` URL,
//! which carries only the query the server wrote.
//!
//! A signing failure adds no credential and is reported like any auth that added none
//! (`AppliedAuth::Incomplete` for an empty required field, `AppliedAuth::Unsupported`
//! naming the problem otherwise): the send runs without credentials and the user is told
//! why. No message carries a key, a secret, a claim or a token.
//!
//! Pure apart from the clock `request_auth` passes in: no IO and no logging.

use std::time::SystemTime;

use api_model::{ApiKeyLocation, AwsSigV4Auth, JwtBearerAuth, OAuth1Auth, OAuth1SignatureMethod};

use crate::jwt::{self, JwtError, KeyKind};
use crate::oauth1::{self, Freshness, OAuth1Error};
use crate::request::ResolvedRequest;
use crate::request_auth::{AppliedAuth, set_header};
use crate::sigv4::{self, SigV4Error, SigningOptions};

/// The kind name an incomplete AWS Signature auth is reported under.
const SIGV4_KIND: &str = "AWS Signature";
/// The kind name an incomplete JWT Bearer auth is reported under.
const JWT_KIND: &str = "JWT Bearer";
/// Postman's JWT query parameter name (`extra`), and its default.
const JWT_QUERY_PARAM_FIELD: &str = "queryParamKey";
const JWT_DEFAULT_QUERY_PARAM: &str = "token";
/// Postman's custom JOSE header (`extra`): JSON text that may hold `{{variables}}`.
const JWT_HEADER_FIELD: &str = "header";

/// The field templates of an AWS SigV4 auth `prepare` resolves before signing.
pub(crate) fn sigv4_templates(auth: &AwsSigV4Auth) -> Vec<String> {
    let mut templates = vec![
        auth.access_key.clone(),
        auth.secret_key.clone(),
        auth.region.clone(),
        auth.service.clone(),
    ];
    templates.extend(auth.session_token.clone());
    templates
}

/// The field templates of a JWT Bearer auth `prepare` resolves before signing: the key,
/// the claims, the prefix, and the custom header and query parameter name when they are
/// text.
pub(crate) fn jwt_templates(auth: &JwtBearerAuth) -> Vec<String> {
    let mut templates = vec![
        auth.secret_or_key.clone(),
        auth.payload.clone(),
        auth.header_prefix.clone(),
    ];
    for field in [JWT_HEADER_FIELD, JWT_QUERY_PARAM_FIELD] {
        if let Some(text) = auth.extra.get(field).and_then(serde_json::Value::as_str) {
            templates.push(text.to_string());
        }
    }
    templates
}

/// Sign `resolved` with `auth` at `now`, its fields resolved through `resolve`. Every value
/// that went on the wire, and the secret key, are pushed to `wire_secrets`.
pub(crate) fn apply_sigv4(
    resolved: &mut ResolvedRequest,
    auth: &AwsSigV4Auth,
    resolve: &impl Fn(&str) -> String,
    now: SystemTime,
    wire_secrets: &mut Vec<String>,
) -> AppliedAuth {
    let auth = AwsSigV4Auth {
        access_key: resolve(&auth.access_key),
        secret_key: resolve(&auth.secret_key),
        session_token: auth.session_token.as_deref().map(resolve),
        region: resolve(&auth.region),
        service: resolve(&auth.service),
        extra: auth.extra.clone(),
    };
    let options = SigningOptions {
        unsigned_payload: auth.unsigned_payload(),
        ..SigningOptions::for_service(&auth.service)
    };
    match sigv4::sign(&auth, resolved, now, options) {
        Ok(signature) => {
            wire_secrets.extend(signature.secret_values().into_iter().map(str::to_string));
            wire_secrets.push(auth.secret_key);
            resolved.settings.keep_authorization = false;
            AppliedAuth::Applied
        }
        Err(SigV4Error::MissingField(missing)) => AppliedAuth::Incomplete {
            kind: SIGV4_KIND,
            missing,
        },
        Err(error) => AppliedAuth::Unsupported {
            kind: sigv4_refusal(error).to_string(),
        },
    }
}

/// The field templates of an OAuth 1.0 auth `prepare` resolves before signing: every field
/// `apply_oauth1` reads.
pub(crate) fn oauth1_templates(auth: &OAuth1Auth) -> Vec<String> {
    let mut templates = vec![
        auth.consumer_key.clone(),
        auth.consumer_secret.clone(),
        auth.token.clone(),
        auth.token_secret.clone(),
        auth.signature_method.clone(),
        auth.version.clone(),
    ];
    templates.extend(
        [
            &auth.realm,
            &auth.nonce,
            &auth.timestamp,
            &auth.callback,
            &auth.verifier,
        ]
        .into_iter()
        .flatten()
        .cloned(),
    );
    templates
}

/// Sign a token from `auth`, its fields resolved through `resolve`, and put it in the
/// `Authorization` header behind the prefix or in the query. The token, the header value
/// and the key are pushed to `wire_secrets`.
pub(crate) fn apply_jwt(
    resolved: &mut ResolvedRequest,
    auth: &JwtBearerAuth,
    resolve: &impl Fn(&str) -> String,
    wire_secrets: &mut Vec<String>,
) -> AppliedAuth {
    let mut auth = auth.clone();
    auth.secret_or_key = resolve(&auth.secret_or_key);
    auth.payload = resolve(&auth.payload);
    auth.header_prefix = resolve(&auth.header_prefix);
    for field in [JWT_HEADER_FIELD, JWT_QUERY_PARAM_FIELD] {
        if let Some(serde_json::Value::String(text)) = auth.extra.get_mut(field) {
            *text = resolve(text);
        }
    }
    let token = match jwt::sign(&auth) {
        Ok(token) => token,
        Err(error) => return jwt_refusal(&error),
    };
    match auth.add_to {
        ApiKeyLocation::Header => {
            let prefix = auth.header_prefix.trim();
            let value = if prefix.is_empty() {
                token.clone()
            } else {
                format!("{prefix} {token}")
            };
            set_header(resolved, "Authorization", value.clone());
            resolved.settings.keep_authorization = false;
            wire_secrets.push(value);
        }
        ApiKeyLocation::Query => {
            let name = jwt_query_param(&auth);
            resolved.url.query_pairs_mut().append_pair(&name, &token);
        }
    }
    wire_secrets.push(token);
    wire_secrets.push(auth.secret_or_key);
    AppliedAuth::Applied
}

/// The query parameter a JWT goes in: Postman's `queryParamKey`, `token` when unset.
fn jwt_query_param(auth: &JwtBearerAuth) -> String {
    auth.extra
        .get(JWT_QUERY_PARAM_FIELD)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(JWT_DEFAULT_QUERY_PARAM)
        .to_string()
}

/// The kind name an incomplete OAuth 1.0 auth is reported under.
const OAUTH1_KIND: &str = "OAuth 1.0";

/// Sign `resolved` with OAuth 1.0 at `now`, the auth's fields resolved through
/// `resolve`. The signature, the header value and both secrets are pushed to
/// `wire_secrets`. In `Authorization` the signature follows no redirect (`keep_authorization`
/// is turned off); see the module notes for the transport's cross-origin rule.
pub fn apply_oauth1(
    resolved: &mut ResolvedRequest,
    auth: &OAuth1Auth,
    resolve: &impl Fn(&str) -> String,
    now: SystemTime,
    wire_secrets: &mut Vec<String>,
) -> AppliedAuth {
    let resolve_optional = |field: &Option<String>| field.as_deref().map(resolve);
    let auth = OAuth1Auth {
        consumer_key: resolve(&auth.consumer_key),
        consumer_secret: resolve(&auth.consumer_secret),
        token: resolve(&auth.token),
        token_secret: resolve(&auth.token_secret),
        signature_method: resolve(&auth.signature_method),
        realm: resolve_optional(&auth.realm),
        nonce: resolve_optional(&auth.nonce),
        timestamp: resolve_optional(&auth.timestamp),
        version: resolve(&auth.version),
        callback: resolve_optional(&auth.callback),
        verifier: resolve_optional(&auth.verifier),
        ..auth.clone()
    };
    let freshness = Freshness::generate(&auth, now);
    match oauth1::sign(&auth, resolved, &freshness) {
        Ok(signature) => {
            wire_secrets.extend(signature.secret_values().into_iter().map(str::to_string));
            // In the query or a form body the signature goes out percent-encoded; a
            // PLAINTEXT one (`secret&secret`) is encoded twice there, and the header
            // carries it encoded once.
            let encoded = oauth1::encode(&signature.signature);
            if auth.supported_signature_method() == Some(OAuth1SignatureMethod::Plaintext) {
                wire_secrets.push(oauth1::encode(&encoded));
            }
            wire_secrets.push(encoded);
            if !auth.token.is_empty() {
                wire_secrets.push(oauth1::encode(&auth.token));
                wire_secrets.push(auth.token.clone());
            }
            wire_secrets.extend(
                [auth.consumer_secret, auth.token_secret]
                    .into_iter()
                    .filter(|secret| !secret.is_empty()),
            );
            resolved.settings.keep_authorization = false;
            AppliedAuth::Applied
        }
        Err(OAuth1Error::MissingField(missing)) => AppliedAuth::Incomplete {
            kind: OAUTH1_KIND,
            missing,
        },
        Err(OAuth1Error::UnsupportedMethod) => AppliedAuth::Unsupported {
            kind: "OAuth 1.0 with a signature method other than HMAC-SHA1, HMAC-SHA256 or \
                   PLAINTEXT"
                .to_string(),
        },
        Err(OAuth1Error::BodyNotHashable) => AppliedAuth::Unsupported {
            kind: "OAuth 1.0 body hash with a file or form-data body".to_string(),
        },
        Err(OAuth1Error::ExistingOAuthParams) => AppliedAuth::Unsupported {
            kind: "OAuth 1.0 with oauth_* parameters already in the URL or body".to_string(),
        },
    }
}

/// What the user is told when a request could not be signed for AWS, in
/// `Warning::AuthUnsupported`'s sentence (`The "<kind>" auth type is not supported yet.`),
/// as Digest's refusals are.
fn sigv4_refusal(error: SigV4Error) -> &'static str {
    match error {
        SigV4Error::MissingField(_) => "AWS Signature with an empty required field",
        SigV4Error::NoHost => "AWS Signature without a host in the URL",
        SigV4Error::BodyNotHashable => {
            "AWS Signature with a file or form-data body (turn on Unsigned payload)"
        }
        SigV4Error::Invalid => "AWS Signature with a header or URL that is not valid HTTP",
    }
}

/// [`sigv4_refusal`] for JWT Bearer: an empty key, secret or payload is an incomplete
/// auth, anything else names the problem. Positions and algorithm names only.
fn jwt_refusal(error: &JwtError) -> AppliedAuth {
    let incomplete = |missing| AppliedAuth::Incomplete {
        kind: JWT_KIND,
        missing,
    };
    let kind = match error {
        JwtError::EmptyPayload => return incomplete("payload"),
        JwtError::EmptySecret => return incomplete("secret"),
        JwtError::EmptyKey { .. } => return incomplete("private key"),
        JwtError::InvalidPayload { line, column } => format!(
            "JWT Bearer with a payload that is not valid JSON (line {line}, column {column})"
        ),
        JwtError::PayloadNotObject { found } => {
            format!("JWT Bearer with a payload that is {found}, not a JSON object")
        }
        JwtError::InvalidHeader { line, column } => format!(
            "JWT Bearer with a custom header that is not valid JSON (line {line}, column {column})"
        ),
        JwtError::HeaderNotObject => {
            "JWT Bearer with a custom header that is not a JSON object".to_string()
        }
        JwtError::HeaderTypNotString => {
            "JWT Bearer with a custom header \"typ\" that is not a string".to_string()
        }
        JwtError::HeaderAlgorithmConflict { algorithm } => format!(
            "JWT Bearer with a custom header \"alg\" other than {}",
            algorithm.as_str()
        ),
        JwtError::InvalidBase64Secret => {
            "JWT Bearer with a base64 secret that is not valid base64".to_string()
        }
        JwtError::MalformedKey { algorithm } => format!(
            "JWT Bearer {} with a key that is not a PEM private key",
            algorithm.as_str()
        ),
        JwtError::EncryptedKey { algorithm } => format!(
            "JWT Bearer {} with a password-protected key",
            algorithm.as_str()
        ),
        JwtError::PublicKey { algorithm } => format!(
            "JWT Bearer {} with a public key or certificate",
            algorithm.as_str()
        ),
        JwtError::WrongKeyType { algorithm, found } => format!(
            "JWT Bearer {} with {} private key",
            algorithm.as_str(),
            match found {
                KeyKind::Rsa => "an RSA",
                KeyKind::Ec => "an EC",
                KeyKind::Ed => "an Ed25519",
            }
        ),
        JwtError::KeyRejected { algorithm } => format!(
            "JWT Bearer {} with a key it cannot sign with",
            algorithm.as_str()
        ),
    };
    AppliedAuth::Unsupported { kind }
}

#[cfg(test)]
#[path = "auth_pipeline_tests.rs"]
mod tests;
