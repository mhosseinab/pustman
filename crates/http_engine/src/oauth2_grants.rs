//! OAuth 2.0 token requests on our own engine (REQ-HTTP-07, RFC 6749 §4.3, §4.4, §5, §6):
//! the client-credentials and password grants, and the refresh-token grant that renews
//! what either returned.
//!
//! The token request goes through the same [`Transport`] as every send, so proxy, TLS and
//! CA settings apply to it as well. It is never handed to `HttpClient`, so neither History
//! nor the Console records it: its body carries the client secret and the password.
//!
//! What this module never does with a credential: print it. [`TokenSet`] and
//! [`OAuthError`] mask every token in `Debug`, `Display` is log-safe, and the identity
//! provider's `error` and `error_description` have our own credentials masked out of them
//! and are capped before anyone sees them; `Debug` and `Display` print neither (only a
//! registered §5.2 code). Tokens are not stored here; the caller owns them.
//!
//! The answer is parsed only up to [`MAX_TOKEN_RESPONSE_BYTES`]. That bounds parsing, not
//! reading: the transport still reads the body into memory up to its spill limit until
//! it supports a per-send body limit.
//!
//! The [`OAuth2Auth`] passed in is already resolved: `{{variables}}` in its fields were
//! substituted by the caller, as for any request.

use std::fmt;
use std::net::IpAddr;

use api_model::{ClientAuthentication, MASK, OAuth2Auth, OAuth2Grant, SecretValues, redact_text};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use time::OffsetDateTime;
use url::{Host, Url};

use crate::error::TransportError;
use crate::request::{Header, RequestBody, ResolvedRequest, SendSettings};
use crate::response::{Response, ResponseBody};
use crate::transport::Transport;

/// The largest token response parsed. A token answer is a few kilobytes at most; anything
/// past this is not one, and is not parsed. This caps parsing only: the transport still
/// reads a body into memory up to its spill limit (`DEFAULT_SPILL_LIMIT`), and will until
/// it supports a per-send body limit.
pub const MAX_TOKEN_RESPONSE_BYTES: usize = 64 * 1024;

/// The most characters of the identity provider's `error_description` shown to the user.
pub const MAX_ERROR_DESCRIPTION_CHARS: usize = 300;

/// The most characters of an `error` code kept. Registered codes are short (RFC 6749
/// §5.2); a long one is server noise.
const MAX_ERROR_CODE_CHARS: usize = 64;

/// The `error` code kept when the server's could not be shown safely.
const UNKNOWN_ERROR: &str = "unknown_error";

/// The error codes RFC 6749 §5.2 registers for the token endpoint: the only server text
/// `Debug` and `Display` print.
const REGISTERED_ERROR_CODES: [&str; 6] = [
    "invalid_request",
    "invalid_client",
    "invalid_grant",
    "unauthorized_client",
    "unsupported_grant_type",
    "invalid_scope",
];

/// The form fields a token request sends that are credentials: masked out of the server's
/// `error` and `error_description` like the client secret, since a provider can echo the
/// request back (an authorization code, a PKCE verifier, a refresh token).
const SECRET_FIELDS: [&str; 4] = ["code", "code_verifier", "refresh_token", "password"];

/// The network a token request goes out on: the proxy, client certificates and CA bundle
/// of the send that needed the token, so a refresh never bypasses a configured
/// proxy. The default is the system proxy, as for any send with no settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TokenNetwork {
    pub network: api_model::NetworkSettings,
    /// Send the token request directly, as the request it serves does.
    pub proxy_bypass: bool,
}

/// What a token endpoint granted (RFC 6749 §5.1).
#[derive(Clone, PartialEq, Eq)]
pub struct TokenSet {
    pub access_token: String,
    /// `Bearer`, as the server spelled it.
    pub token_type: String,
    /// When the access token stops working, from `expires_in` and the clock at the time
    /// the answer arrived. `None` when the server did not say.
    pub expires_at: Option<OffsetDateTime>,
    pub refresh_token: Option<String>,
    /// The granted scope; the requested one when the server omitted it (RFC 6749 §5.1:
    /// omitted means identical to the request).
    pub scope: Option<String>,
}

impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSet")
            .field("access_token", &MASK)
            .field("token_type", &self.token_type)
            .field("expires_at", &self.expires_at)
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| MASK))
            .field("scope", &self.scope)
            .finish()
    }
}

/// Why no token came back. [`OAuthError::user_message`] is the text the UI shows; `Debug`
/// and `Display` carry no token, credential or server-provided description and are safe
/// to log.
#[derive(Clone, PartialEq, thiserror::Error)]
pub enum OAuthError {
    /// The auth has no token URL, or it is not a URL.
    #[error("The token URL is not a valid URL.")]
    InvalidTokenUrl,

    /// The token URL is plain `http` to a host that is not this machine: the client
    /// secret and password would cross the network in clear (RFC 6749 §3.2).
    #[error("The token URL must use https.")]
    InsecureTokenUrl,

    /// This grant does not fetch its token with a single POST (this module covers client
    /// credentials, password and refresh).
    #[error("This grant type cannot request a token here.")]
    UnsupportedGrant { grant: &'static str },

    /// [`refresh`] was asked to renew a token set that has no refresh token.
    #[error("There is no refresh token to renew the access token with.")]
    NoRefreshToken,

    /// The request did not complete.
    #[error("{0}")]
    Transport(TransportError),

    /// The token endpoint answered with a redirect. It is not followed: RFC 6749 defines
    /// none for this endpoint and following one would carry the credentials elsewhere.
    #[error("The token endpoint answered with a redirect ({status}).")]
    Redirected { status: u16 },

    /// The identity provider refused the request with an RFC 6749 §5.2 error.
    #[error("The token endpoint refused the request ({}).", log_safe_code(.error))]
    Server {
        status: u16,
        /// The §5.2 `error` code for the UI: our credentials masked out, limited to its
        /// permitted characters and capped. `Debug` and `Display` print it only when it is
        /// a registered code (see `log_safe_code`).
        error: String,
        /// The server's `error_description`: capped, our credentials masked out.
        description: Option<String>,
    },

    /// A non-success answer that is not an RFC 6749 error.
    #[error("The token endpoint answered {status}.")]
    UnexpectedStatus { status: u16 },

    /// A success answer that holds no usable token.
    #[error("The token endpoint's answer is not a valid token response: {reason}.")]
    InvalidResponse { reason: &'static str },
}

impl fmt::Debug for OAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OAuthError::Transport(error) => f.debug_tuple("Transport").field(error).finish(),
            OAuthError::Server {
                status,
                error,
                description,
            } => f
                .debug_struct("Server")
                .field("status", status)
                .field("error", &log_safe_code(error))
                .field(
                    "description_chars",
                    &description
                        .as_ref()
                        .map(|description| description.chars().count()),
                )
                .finish(),
            OAuthError::UnsupportedGrant { grant } => f
                .debug_struct("UnsupportedGrant")
                .field("grant", grant)
                .finish(),
            OAuthError::Redirected { status } => f
                .debug_struct("Redirected")
                .field("status", status)
                .finish(),
            OAuthError::UnexpectedStatus { status } => f
                .debug_struct("UnexpectedStatus")
                .field("status", status)
                .finish(),
            OAuthError::InvalidResponse { reason } => f
                .debug_struct("InvalidResponse")
                .field("reason", reason)
                .finish(),
            OAuthError::InvalidTokenUrl => f.write_str("InvalidTokenUrl"),
            OAuthError::InsecureTokenUrl => f.write_str("InsecureTokenUrl"),
            OAuthError::NoRefreshToken => f.write_str("NoRefreshToken"),
        }
    }
}

impl OAuthError {
    /// The message shown to the user, with a fix where there is one. It may quote the
    /// identity provider's `error_description`, so it is for the UI, not for logs.
    pub fn user_message(&self) -> String {
        match self {
            OAuthError::InvalidTokenUrl => "The token URL is not a valid http(s) URL, or it \
                 carries a user name or password. Enter the identity provider's token \
                 endpoint, and put the client ID and secret in their own fields."
                .to_string(),
            OAuthError::InsecureTokenUrl => "The token URL must use https. Plain http is \
                 allowed only for a local identity provider addressed by its loopback IP \
                 (127.0.0.1 or [::1]), not by the name localhost (RFC 8252 §8.3)."
                .to_string(),
            OAuthError::UnsupportedGrant { grant } => format!(
                "The {grant} grant cannot request a token this way. Use client credentials \
                 or password."
            ),
            OAuthError::NoRefreshToken => "There is no refresh token to renew the access \
                 token with. Get a new access token."
                .to_string(),
            OAuthError::Transport(error) => format!(
                "Could not reach the token endpoint. {}",
                error.user_message()
            ),
            OAuthError::Redirected { status } => format!(
                "The token endpoint answered with a redirect ({status}), which is not \
                 followed with credentials. Use the final token URL."
            ),
            OAuthError::Server {
                status,
                error,
                description,
            } => match description {
                Some(description) => format!(
                    "The token endpoint refused the request ({status} {error}): {description}"
                ),
                None => format!("The token endpoint refused the request ({status} {error})."),
            },
            OAuthError::UnexpectedStatus { status } => format!(
                "The token endpoint answered {status} without an OAuth error. Check the \
                 token URL."
            ),
            OAuthError::InvalidResponse { reason } => {
                format!("The token endpoint's answer is not a valid token response: {reason}.")
            }
        }
    }
}

/// Request a token with the auth's grant: client credentials (RFC 6749 §4.4) or password
/// (§4.3). The token's expiry is read against the system clock.
///
/// # Errors
///
/// An [`OAuthError`] the UI shows through [`OAuthError::user_message`].
pub async fn request_token(
    auth: &OAuth2Auth,
    transport: &dyn Transport,
) -> Result<TokenSet, OAuthError> {
    request_token_with_clock(auth, transport, OffsetDateTime::now_utc).await
}

/// [`request_token`] with the clock `expires_at` is computed from.
///
/// # Errors
///
/// See [`request_token`].
pub async fn request_token_with_clock(
    auth: &OAuth2Auth,
    transport: &dyn Transport,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<TokenSet, OAuthError> {
    request_token_on_network(auth, transport, &TokenNetwork::default(), clock).await
}

/// [`request_token_with_clock`] over `network`: the proxy and TLS settings the request
/// the token is for goes out on — the app's network settings and the request's proxy
/// bypass — so obtaining a token never bypasses a configured proxy.
///
/// # Errors
///
/// See [`request_token`].
pub async fn request_token_on_network(
    auth: &OAuth2Auth,
    transport: &dyn Transport,
    network: &TokenNetwork,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<TokenSet, OAuthError> {
    let mut fields = Vec::new();
    match &auth.grant {
        OAuth2Grant::ClientCredentials => {
            fields.push(("grant_type", "client_credentials"));
        }
        OAuth2Grant::Password { username, password } => {
            fields.push(("grant_type", "password"));
            fields.push(("username", username.as_str()));
            fields.push(("password", password.as_str()));
        }
        OAuth2Grant::AuthorizationCode { .. } => {
            return Err(OAuthError::UnsupportedGrant {
                grant: "authorization code",
            });
        }
        OAuth2Grant::Implicit { .. } => {
            return Err(OAuthError::UnsupportedGrant { grant: "implicit" });
        }
    }
    if !auth.scope.is_empty() {
        fields.push(("scope", auth.scope.as_str()));
    }
    if let Some(audience) = auth
        .audience
        .as_deref()
        .filter(|audience| !audience.is_empty())
    {
        fields.push(("audience", audience));
    }
    let requested_scope = Some(auth.scope.clone()).filter(|scope| !scope.is_empty());
    exchange_on(
        auth,
        fields,
        transport,
        network,
        clock,
        requested_scope,
        None,
    )
    .await
}

/// Run the refresh-token grant (RFC 6749 §6) for `tokens`, with the client
/// authentication and token URL of `auth`. The expiry is read against the system clock.
///
/// The new set keeps the old refresh token when the server issued none (§6: issuing a
/// new one is optional) and the old scope when the server omitted it.
///
/// # Errors
///
/// [`OAuthError::NoRefreshToken`] when `tokens` has none; otherwise as [`request_token`].
pub async fn refresh(
    auth: &OAuth2Auth,
    tokens: &TokenSet,
    transport: &dyn Transport,
) -> Result<TokenSet, OAuthError> {
    refresh_with_clock(auth, tokens, transport, OffsetDateTime::now_utc).await
}

/// [`refresh`] with the clock `expires_at` is computed from.
///
/// # Errors
///
/// See [`refresh`].
pub async fn refresh_with_clock(
    auth: &OAuth2Auth,
    tokens: &TokenSet,
    transport: &dyn Transport,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<TokenSet, OAuthError> {
    refresh_on_network(auth, tokens, transport, &TokenNetwork::default(), clock).await
}

/// [`refresh_with_clock`] over `network`: the proxy and TLS settings of the send the
/// refresh serves.
///
/// # Errors
///
/// See [`refresh`].
pub async fn refresh_on_network(
    auth: &OAuth2Auth,
    tokens: &TokenSet,
    transport: &dyn Transport,
    network: &TokenNetwork,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<TokenSet, OAuthError> {
    let refresh_token = tokens
        .refresh_token
        .as_deref()
        .filter(|token| !token.is_empty())
        .ok_or(OAuthError::NoRefreshToken)?;
    // No `scope`: omitted means the scope originally granted (§6), which is what a
    // renewal wants.
    let fields = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    exchange_on(
        auth,
        fields,
        transport,
        network,
        clock,
        tokens.scope.clone(),
        Some(refresh_token),
    )
    .await
}

/// POST `fields` to the token URL with the client authentication of `auth`, and read the
/// answer (RFC 6749 §5).
// Every product path now names its network (`exchange_on`); the send tests still call
// this default-network form.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn exchange(
    auth: &OAuth2Auth,
    fields: Vec<(&str, &str)>,
    transport: &dyn Transport,
    clock: impl Fn() -> OffsetDateTime,
    fallback_scope: Option<String>,
    previous_refresh_token: Option<&str>,
) -> Result<TokenSet, OAuthError> {
    exchange_on(
        auth,
        fields,
        transport,
        &TokenNetwork::default(),
        clock,
        fallback_scope,
        previous_refresh_token,
    )
    .await
}

/// [`exchange`] over `network`.
pub(crate) async fn exchange_on(
    auth: &OAuth2Auth,
    mut fields: Vec<(&str, &str)>,
    transport: &dyn Transport,
    network: &TokenNetwork,
    clock: impl Fn() -> OffsetDateTime,
    fallback_scope: Option<String>,
    previous_refresh_token: Option<&str>,
) -> Result<TokenSet, OAuthError> {
    let token_url = checked_token_url(&auth.token_url)?;

    let mut headers = vec![
        Header::new("Content-Type", "application/x-www-form-urlencoded"),
        Header::new("Accept", "application/json"),
    ];
    // A public client with no id authenticates with nothing; otherwise one method only
    // (RFC 6749 §2.3.1: a client must not use more than one).
    if !auth.client_id.is_empty() {
        match auth.client_authentication {
            ClientAuthentication::Header => {
                headers.push(Header::new(
                    "Authorization",
                    basic_client_authorization(&auth.client_id, &auth.client_secret),
                ));
            }
            ClientAuthentication::Body => {
                fields.push(("client_id", auth.client_id.as_str()));
                if !auth.client_secret.is_empty() {
                    fields.push(("client_secret", auth.client_secret.as_str()));
                }
            }
        }
    }
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter())
        .finish();

    let settings = SendSettings {
        // Never follow a redirect carrying credentials; one comes back as
        // `OAuthError::Redirected`.
        follow_redirects: false,
        keep_authorization: false,
        verify_tls: true,
        // The workspace's cookies are for the APIs it calls, not the identity provider,
        // and the provider's cookies do not belong in the jar.
        disable_cookie_jar: true,
        network: network.network.clone(),
        proxy_bypass: network.proxy_bypass,
        ..SendSettings::default()
    };
    let request = ResolvedRequest {
        method: api_model::Method::Post,
        url: token_url,
        headers,
        auto_headers: Vec::new(),
        body: RequestBody::Bytes(body.into_bytes()),
        settings,
        auth_header_names: Vec::new(),
        auth_in_body: false,
    };

    let response = transport
        .send(request)
        .await
        .map_err(OAuthError::Transport)?;

    let secrets = SentSecrets::new(
        [auth.client_secret.as_str()]
            .into_iter()
            .chain(password_of(&auth.grant))
            .chain(previous_refresh_token)
            .chain(
                fields
                    .iter()
                    .filter(|(name, _)| SECRET_FIELDS.contains(name))
                    .map(|(_, value)| *value),
            ),
    );
    read_token_response(
        &response,
        &clock,
        fallback_scope,
        previous_refresh_token,
        &secrets,
    )
}

/// The secrets this request sent, for scrubbing the server's text before it is shown.
pub(crate) struct SentSecrets<'a> {
    raw: Vec<&'a str>,
    masked: SecretValues,
}

impl<'a> SentSecrets<'a> {
    pub(crate) fn new(values: impl Iterator<Item = &'a str>) -> Self {
        let raw: Vec<&str> = values.filter(|value| !value.is_empty()).collect();
        let masked = SecretValues::from_values(raw.iter().copied());
        Self { raw, masked }
    }

    /// `text` with every sent secret masked, or `None` when one survives masking — a
    /// value `SecretValues` refuses (too short to mask) — so it is never shown.
    fn scrub(&self, text: &str) -> Option<String> {
        let masked = redact_text(text, &self.masked);
        if self.raw.iter().any(|secret| masked.contains(secret)) {
            return None;
        }
        Some(masked)
    }
}

fn password_of(grant: &OAuth2Grant) -> Option<&str> {
    match grant {
        OAuth2Grant::Password { password, .. } => Some(password.as_str()),
        OAuth2Grant::ClientCredentials
        | OAuth2Grant::AuthorizationCode { .. }
        | OAuth2Grant::Implicit { .. } => None,
    }
}

/// The token URL, refused unless it is https or plain http to this machine.
fn checked_token_url(token_url: &str) -> Result<Url, OAuthError> {
    let url = Url::parse(token_url.trim()).map_err(|_| OAuthError::InvalidTokenUrl)?;
    // Userinfo would reach the wire as a second Basic credential beside the client's.
    if !url.username().is_empty() || url.password().is_some() {
        return Err(OAuthError::InvalidTokenUrl);
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback_ip(&url) => Ok(url),
        "http" => Err(OAuthError::InsecureTokenUrl),
        _ => Err(OAuthError::InvalidTokenUrl),
    }
}

/// A loopback IP literal. The name `localhost` is not one: it is resolved and may not
/// stay on this machine, which is why RFC 8252 §8.3 advises the literal.
pub(crate) fn is_loopback_ip(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(address)) => IpAddr::V4(address).is_loopback(),
        Some(Host::Ipv6(address)) => IpAddr::V6(address).is_loopback(),
        Some(Host::Domain(_)) | None => false,
    }
}

/// `Basic` over the form-urlencoded id and secret (RFC 6749 §2.3.1, Appendix B).
fn basic_client_authorization(client_id: &str, client_secret: &str) -> String {
    let id: String = url::form_urlencoded::byte_serialize(client_id.as_bytes()).collect();
    let secret: String = url::form_urlencoded::byte_serialize(client_secret.as_bytes()).collect();
    format!("Basic {}", STANDARD.encode(format!("{id}:{secret}")))
}

/// Turn the token endpoint's answer into a [`TokenSet`] or the §5.2 error it carries.
fn read_token_response(
    response: &Response,
    clock: &impl Fn() -> OffsetDateTime,
    fallback_scope: Option<String>,
    previous_refresh_token: Option<&str>,
    secrets: &SentSecrets<'_>,
) -> Result<TokenSet, OAuthError> {
    let status = response.status;
    if (300..400).contains(&status) {
        return Err(OAuthError::Redirected { status });
    }
    let success = (200..300).contains(&status);
    let json = match bounded_json(&response.body) {
        Ok(json) => json,
        Err(reason) if success => return Err(OAuthError::InvalidResponse { reason }),
        Err(_) => return Err(OAuthError::UnexpectedStatus { status }),
    };
    // Some providers answer 200 with an error object; it is still a refusal.
    if let Some(error) = server_error(&json, status, secrets)
        && (!success || json.get("access_token").is_none())
    {
        return Err(error);
    }
    if !success {
        return Err(OAuthError::UnexpectedStatus { status });
    }

    let access_token = json
        .get("access_token")
        .and_then(serde_json::Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or(OAuthError::InvalidResponse {
            reason: "it has no access_token",
        })?;
    // REQUIRED by §5.1, but omitted by enough providers that refusing would lock users
    // out; the token is used as a bearer token either way.
    let token_type = json
        .get("token_type")
        .and_then(serde_json::Value::as_str)
        .filter(|token_type| !token_type.is_empty())
        .unwrap_or("Bearer");
    let expires_at = json
        .get("expires_in")
        .and_then(expires_in_seconds)
        .and_then(|seconds| clock().checked_add(time::Duration::seconds(seconds)));
    let refresh_token = json
        .get("refresh_token")
        .and_then(serde_json::Value::as_str)
        .filter(|token| !token.is_empty())
        .or(previous_refresh_token)
        .map(str::to_string);
    let scope = json
        .get("scope")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or(fallback_scope);

    Ok(TokenSet {
        access_token: access_token.to_string(),
        token_type: token_type.to_string(),
        expires_at,
        refresh_token,
        scope,
    })
}

/// The body as a JSON object, if it is a small enough one.
fn bounded_json(
    body: &ResponseBody,
) -> Result<serde_json::Map<String, serde_json::Value>, &'static str> {
    let bytes = match body {
        ResponseBody::Bytes(bytes) => bytes.as_slice(),
        ResponseBody::File { .. } | ResponseBody::Spilled { .. } => {
            return Err("it is too large");
        }
        ResponseBody::EventStream(_) => return Err("it is an event stream"),
    };
    if bytes.len() > MAX_TOKEN_RESPONSE_BYTES {
        return Err("it is too large");
    }
    match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(serde_json::Value::Object(object)) => Ok(object),
        Ok(_) => Err("it is not a JSON object"),
        Err(_) => Err("it is not JSON"),
    }
}

/// `expires_in` as whole seconds: a number or a numeric string, as providers send either.
/// Anything negative or unreadable means the server did not say.
pub(crate) fn expires_in_seconds(value: &serde_json::Value) -> Option<i64> {
    match value {
        // `3600.0` is a float to serde_json. The range check makes the cast exact: an
        // integral value inside `0..=u32::MAX` always fits an `i64`.
        serde_json::Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|seconds| {
                    seconds.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(seconds)
                })
                .map(|seconds| seconds as i64)
        }),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|seconds: &i64| *seconds >= 0)
}

/// The RFC 6749 §5.2 error the answer carries, if any.
fn server_error(
    json: &serde_json::Map<String, serde_json::Value>,
    status: u16,
    secrets: &SentSecrets<'_>,
) -> Option<OAuthError> {
    let code = json.get("error").and_then(serde_json::Value::as_str)?;
    let error = sanitized_code(code, secrets).unwrap_or_else(|| UNKNOWN_ERROR.to_string());
    let description = json
        .get("error_description")
        .and_then(serde_json::Value::as_str)
        .and_then(|description| sanitized_description(description, secrets))
        .filter(|description| !description.is_empty());
    Some(OAuthError::Server {
        status,
        error,
        description,
    })
}

/// The §5.2 `error` code as the UI may show it, or `None` when nothing safe is left.
///
/// The order matters. The whole raw code is scrubbed first, because filtering or capping
/// first could cut an echoed credential (one over the cap, or holding a `"` the charset
/// drops) into a fragment that no longer matches it. It is scrubbed again after the
/// filter, because dropping characters can join two halves into a credential, and only
/// then capped, when no credential is left whole to cut.
pub(crate) fn sanitized_code(code: &str, secrets: &SentSecrets<'_>) -> Option<String> {
    let scrubbed = secrets.scrub(code)?;
    // §5.2 limits `error` to %x20-21 / %x23-5B / %x5D-7E; anything else is dropped.
    let filtered: String = scrubbed
        .chars()
        .filter(
            |character| matches!(*character, '\x20'..='\x21' | '\x23'..='\x5b' | '\x5d'..='\x7e'),
        )
        .collect();
    let rescrubbed = secrets.scrub(filtered.trim())?;
    let capped: String = rescrubbed.chars().take(MAX_ERROR_CODE_CHARS).collect();
    Some(capped).filter(|capped| !capped.is_empty())
}

/// The `error` code as `Debug` and `Display` print it: a code RFC 6749 §5.2 registers,
/// verbatim, and otherwise only its length. Server text never reaches a log.
fn log_safe_code(error: &str) -> String {
    if REGISTERED_ERROR_CODES.contains(&error) {
        error.to_string()
    } else {
        format!("unknown error, {} chars", error.chars().count())
    }
}

/// The server's free text as it may be shown: our own credentials masked out (a server
/// can echo them back), control characters gone, capped in length. `None` when a
/// credential could not be masked out of it.
pub(crate) fn sanitized_description(
    description: &str,
    secrets: &SentSecrets<'_>,
) -> Option<String> {
    // Masked before the cap, so a cut can never leave part of one of our secrets behind.
    let masked = secrets.scrub(description)?;
    let mut shown: String = masked
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(MAX_ERROR_DESCRIPTION_CHARS)
        .collect();
    if masked.chars().count() > MAX_ERROR_DESCRIPTION_CHARS {
        shown.push('…');
    }
    Some(shown.trim().to_string())
}

#[cfg(test)]
#[path = "oauth2_test_support.rs"]
pub(crate) mod oauth2_test_support;

#[cfg(test)]
#[path = "oauth2_grants_tests.rs"]
mod tests;
