//! The OAuth 2.0 browser grants (REQ-HTTP-07): authorization code with PKCE (RFC 6749
//! §4.1, RFC 7636) and the legacy implicit grant (§4.2), through the **system browser**
//! and a one-shot loopback redirect `http://127.0.0.1:<port>/callback` (RFC 8252 §7.3).
//! There is no embedded browser: the caller opens the authorize URL (`cx.open_url`).
//!
//! The loopback listener:
//! - binds `127.0.0.1:0` only — never `0.0.0.0` or `::` — and is named by its IP literal
//!   in the redirect URI, not by `localhost` (RFC 8252 §8.3);
//! - accepts only requests whose `Host` is that exact address (a DNS-rebinding page
//!   cannot reach it under another name);
//! - is one-shot: the first request to `/callback` that carries a callback decides the
//!   flow, success or failure, and the listener then shuts down. Any other path answers
//!   404 without consuming it, because browsers fetch `/favicon.ico` on their own;
//! - caps every request head ([`MAX_REQUEST_HEAD_BYTES`]) and body
//!   ([`MAX_CALLBACK_BODY_BYTES`]), holds at most [`MAX_CONNECTIONS`] connections and
//!   drops each after [`AuthorizeOptions::request_timeout`], so an idle or trickling
//!   connection (slowloris) cannot hold the flow;
//! - gives up after [`AuthorizeOptions::timeout`], five minutes by default.
//!
//! The pages it serves are static: nothing from the request is reflected into them. They
//! are `no-store`, `no-referrer`, and allow no script except the implicit grant's own
//! fragment poster, pinned by its hash in the Content-Security-Policy. That script posts
//! the URL fragment only to the same loopback origin, and a POST from any other `Origin`
//! is refused without consuming the callback.
//!
//! `state` is 256 bits from the thread CSPRNG and is compared in constant time; a callback
//! without the right one fails the flow, and its code is never exchanged. The code
//! exchange itself is the grants module's: [`crate::oauth2_grants`] posts it, maps its errors and
//! parses the [`TokenSet`].
//!
//! The code, the verifier, the state and every token are credentials: no `Debug` here
//! prints them, and nothing here logs.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use api_model::{MASK, OAuth2Auth, OAuth2Grant};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures::StreamExt as _;
use futures::channel::oneshot;
use futures::stream::FuturesUnordered;
use hmac::{Hmac, Mac};
use http_body_util::{BodyExt as _, Limited};
use hyper::body::Incoming;
use hyper::header::{self, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use url::Url;

use crate::oauth2_grants::{
    OAuthError, SentSecrets, TokenNetwork, TokenSet, exchange_on, expires_in_seconds,
    is_loopback_ip, sanitized_code, sanitized_description,
};
use crate::transport::Transport;

/// How long the user has to finish signing in before the listener gives up.
pub const DEFAULT_AUTHORIZE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// How long the listener waits after a failed `accept` before trying again.
const ACCEPT_RETRY_PAUSE: Duration = Duration::from_millis(100);

/// How long one connection to the listener may take, from accept to response.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest request head (request line and headers) the listener reads. hyper's
/// minimum is 8 KiB; a callback URL is far shorter.
pub const MAX_REQUEST_HEAD_BYTES: usize = 16 * 1024;

/// The largest body the implicit grant's fragment poster may send.
pub const MAX_CALLBACK_BODY_BYTES: usize = 16 * 1024;

/// The most connections the listener holds at once. Browsers open a few speculative ones;
/// past this, new ones are closed unanswered until one finishes.
pub const MAX_CONNECTIONS: usize = 16;

/// The redirect path (PRD REQ-HTTP-07).
const CALLBACK_PATH: &str = "/callback";

/// Random bytes in `state` and in the PKCE verifier: 256 bits each. Base64url makes 43
/// characters of them, RFC 7636 §4.1's minimum verifier length.
const RANDOM_BYTES: usize = 32;

/// The query parameters this module sets on the authorize URL. A copy already in the
/// configured authorize URL is dropped, so the server never sees two of one.
const AUTHORIZE_PARAMETERS: [&str; 8] = [
    "response_type",
    "client_id",
    "redirect_uri",
    "scope",
    "state",
    "code_challenge",
    "code_challenge_method",
    "audience",
];

/// The error codes RFC 6749 §4.1.2.1 and §4.2.2.1 register for the authorization
/// endpoint: the only server text `Debug` and `Display` print.
const REGISTERED_ERROR_CODES: [&str; 7] = [
    "invalid_request",
    "unauthorized_client",
    "access_denied",
    "unsupported_response_type",
    "invalid_scope",
    "server_error",
    "temporarily_unavailable",
];

/// The `error` code kept when the server's could not be shown safely.
const UNKNOWN_ERROR: &str = "unknown_error";

/// Timeouts of one browser flow; the defaults are the product's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthorizeOptions {
    /// How long to wait for the browser to come back to the callback.
    pub timeout: Duration,
    /// How long one connection to the listener may take.
    pub request_timeout: Duration,
}

impl Default for AuthorizeOptions {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_AUTHORIZE_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        }
    }
}

/// Why the browser flow produced no token. [`AuthorizeError::user_message`] is the text
/// the UI shows; `Debug` and `Display` carry no credential and no server-provided
/// description, and are safe to log.
#[derive(Clone, PartialEq, thiserror::Error)]
pub enum AuthorizeError {
    /// The auth has no authorize URL, or it is not a usable one.
    #[error("The authorize URL is not a valid URL.")]
    InvalidAuthorizeUrl,

    /// The authorize URL is plain `http` to a host that is not this machine.
    #[error("The authorize URL must use https.")]
    InsecureAuthorizeUrl,

    /// The grant is not a browser grant (client credentials and password are
    /// [`crate::oauth2_grants::request_token`]'s).
    #[error("This grant type does not sign in through the browser.")]
    UnsupportedGrant { grant: &'static str },

    /// The loopback listener could not be opened.
    #[error("The sign-in callback listener could not start ({kind}).")]
    Listener { kind: std::io::ErrorKind },

    /// The listener stopped without an answer.
    #[error("The sign-in callback listener stopped.")]
    ListenerStopped,

    /// The browser did not come back in time.
    #[error("Sign-in timed out.")]
    TimedOut,

    /// The callback's `state` was missing or not the one sent: it may be forged (RFC 6749
    /// §10.12), so its code was not used.
    #[error("The sign-in callback's state did not match.")]
    StateMismatch,

    /// The identity provider refused (RFC 6749 §4.1.2.1, §4.2.2.1).
    #[error("The identity provider refused the sign-in ({}).", log_safe_code(.error))]
    Denied {
        /// The `error` code: limited to its permitted characters and capped.
        error: String,
        /// The `error_description`: capped, control characters removed.
        description: Option<String>,
    },

    /// The callback is not a valid authorization response.
    #[error("The sign-in callback is not valid: {reason}.")]
    InvalidCallback { reason: &'static str },

    /// The code exchange failed.
    #[error("{0}")]
    Token(OAuthError),
}

impl fmt::Debug for AuthorizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthorizeError::Denied { error, description } => f
                .debug_struct("Denied")
                .field("error", &log_safe_code(error))
                .field(
                    "description_chars",
                    &description
                        .as_ref()
                        .map(|description| description.chars().count()),
                )
                .finish(),
            AuthorizeError::Token(error) => f.debug_tuple("Token").field(error).finish(),
            AuthorizeError::UnsupportedGrant { grant } => f
                .debug_struct("UnsupportedGrant")
                .field("grant", grant)
                .finish(),
            AuthorizeError::Listener { kind } => {
                f.debug_struct("Listener").field("kind", kind).finish()
            }
            AuthorizeError::InvalidCallback { reason } => f
                .debug_struct("InvalidCallback")
                .field("reason", reason)
                .finish(),
            AuthorizeError::InvalidAuthorizeUrl => f.write_str("InvalidAuthorizeUrl"),
            AuthorizeError::InsecureAuthorizeUrl => f.write_str("InsecureAuthorizeUrl"),
            AuthorizeError::ListenerStopped => f.write_str("ListenerStopped"),
            AuthorizeError::TimedOut => f.write_str("TimedOut"),
            AuthorizeError::StateMismatch => f.write_str("StateMismatch"),
        }
    }
}

impl AuthorizeError {
    /// The message shown to the user, with a fix where there is one. It may quote the
    /// identity provider's `error_description`, so it is for the UI, not for logs.
    pub fn user_message(&self) -> String {
        match self {
            AuthorizeError::InvalidAuthorizeUrl => "The authorize URL is not a valid http(s) \
                 URL, or it carries a user name, password or #fragment. Enter the identity \
                 provider's authorization endpoint."
                .to_string(),
            AuthorizeError::InsecureAuthorizeUrl => "The authorize URL must use https. Plain \
                 http is allowed only for a local identity provider addressed by its loopback \
                 IP (127.0.0.1 or [::1])."
                .to_string(),
            AuthorizeError::UnsupportedGrant { grant } => format!(
                "The {grant} grant does not sign in through the browser. Use Get New Access \
                 Token for it instead."
            ),
            AuthorizeError::Listener { kind } => format!(
                "Pustman could not open the local sign-in callback on 127.0.0.1 ({kind}). \
                 Check that a firewall or security tool allows local connections, then try \
                 again."
            ),
            AuthorizeError::ListenerStopped => "The local sign-in callback stopped before the \
                 browser came back. Try again."
                .to_string(),
            AuthorizeError::TimedOut => "Sign-in timed out: the browser did not come back to \
                 Pustman. Finish signing in within 5 minutes, then try again."
                .to_string(),
            AuthorizeError::StateMismatch => "The sign-in callback did not carry the state \
                 Pustman sent, so it was rejected (it may not come from your sign-in). Try \
                 again."
                .to_string(),
            AuthorizeError::Denied { error, description } => match description {
                Some(description) => {
                    format!("The identity provider refused the sign-in ({error}): {description}")
                }
                None => format!("The identity provider refused the sign-in ({error})."),
            },
            AuthorizeError::InvalidCallback { reason } => format!(
                "The sign-in callback is not a valid authorization response: {reason}. Check \
                 the grant type and the identity provider's redirect settings."
            ),
            AuthorizeError::Token(error) => error.user_message(),
        }
    }
}

/// The PKCE pair of one flow (RFC 7636 §4.1, §4.2): a random verifier and its S256
/// challenge. `plain` is never used.
#[derive(Clone)]
pub(crate) struct Pkce {
    verifier: String,
    challenge: String,
}

impl Pkce {
    pub(crate) fn generate() -> Self {
        let verifier = random_token();
        let challenge = challenge_for(&verifier);
        Self {
            verifier,
            challenge,
        }
    }

    pub(crate) fn verifier(&self) -> &str {
        &self.verifier
    }

    pub(crate) fn challenge(&self) -> &str {
        &self.challenge
    }
}

impl fmt::Debug for Pkce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pkce")
            .field("verifier", &MASK)
            .field("challenge", &self.challenge)
            .finish()
    }
}

/// `BASE64URL-ENCODE(SHA256(ASCII(code_verifier)))` (RFC 7636 §4.2).
pub(crate) fn challenge_for(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The `state` of one flow (RFC 6749 §10.12).
#[derive(Clone)]
pub(crate) struct OAuthState(String);

impl OAuthState {
    pub(crate) fn generate() -> Self {
        Self(random_token())
    }

    fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `received` is this state, in time independent of where they differ. Both
    /// are MACed first, and `CtOutput`'s equality is constant-time, so neither the
    /// position of a difference nor a length difference shows in the timing.
    fn matches(&self, received: &str) -> bool {
        match (state_tag(&self.0), state_tag(received)) {
            (Some(expected), Some(received)) => expected == received,
            _ => false,
        }
    }
}

impl fmt::Debug for OAuthState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(MASK)
    }
}

fn state_tag(value: &str) -> Option<hmac::digest::CtOutput<Hmac<Sha256>>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(b"pustman oauth2 state").ok()?;
    mac.update(value.as_bytes());
    Some(mac.finalize())
}

/// [`RANDOM_BYTES`] from the thread CSPRNG, base64url without padding: only RFC 3986
/// unreserved characters, as RFC 7636 §4.1 requires of a verifier.
fn random_token() -> String {
    let mut bytes = [0u8; RANDOM_BYTES];
    rand::fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// What the authorize request asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResponseKind {
    /// `response_type=code`: the code comes back in the callback's query.
    Code,
    /// `response_type=token` (implicit, legacy): the token comes back in the URL fragment,
    /// which only a page script can read and post back.
    Token,
}

impl ResponseKind {
    fn response_type(self) -> &'static str {
        match self {
            ResponseKind::Code => "code",
            ResponseKind::Token => "token",
        }
    }
}

/// A callback's parameters, with its `state` already checked. Every value is a
/// credential or rides with one, so `Debug` shows names only.
struct CallbackParams(BTreeMap<String, String>);

impl CallbackParams {
    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .get(name)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }
}

impl fmt::Debug for CallbackParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

/// Run the browser grant of `auth` — authorization code (with PKCE unless the user turned
/// it off) or implicit — and return its token. `open_url` opens the authorize URL in the
/// system browser (the app passes `cx.open_url`); `runtime` runs the loopback listener.
/// Expiry is read against the system clock; the timeouts are the defaults.
///
/// Dropping the returned future closes the listener.
///
/// The implicit grant is legacy (`OAuth2Grant::is_legacy`); the UI flags it, and its
/// pages say so.
///
/// # Errors
///
/// An [`AuthorizeError`] the UI shows through [`AuthorizeError::user_message`].
pub async fn authorize(
    auth: &OAuth2Auth,
    transport: &dyn Transport,
    runtime: &tokio::runtime::Handle,
    open_url: impl FnOnce(Url),
) -> Result<TokenSet, AuthorizeError> {
    authorize_with(
        auth,
        transport,
        runtime,
        open_url,
        AuthorizeOptions::default(),
        OffsetDateTime::now_utc,
    )
    .await
}

/// [`authorize`] with its timeouts and the clock `expires_at` is computed from.
///
/// # Errors
///
/// See [`authorize`].
pub async fn authorize_with(
    auth: &OAuth2Auth,
    transport: &dyn Transport,
    runtime: &tokio::runtime::Handle,
    open_url: impl FnOnce(Url),
    options: AuthorizeOptions,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<TokenSet, AuthorizeError> {
    authorize_on_network(
        auth,
        transport,
        &TokenNetwork::default(),
        runtime,
        open_url,
        options,
        clock,
    )
    .await
}

/// [`authorize_with`] with the code exchange over `network`: the app's proxy and TLS
/// settings, so getting a token never bypasses a configured proxy. The browser
/// leg is the system browser's own.
///
/// # Errors
///
/// See [`authorize`].
pub async fn authorize_on_network(
    auth: &OAuth2Auth,
    transport: &dyn Transport,
    network: &TokenNetwork,
    runtime: &tokio::runtime::Handle,
    open_url: impl FnOnce(Url),
    options: AuthorizeOptions,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<TokenSet, AuthorizeError> {
    let (auth_url, kind, use_pkce) = match &auth.grant {
        OAuth2Grant::AuthorizationCode { auth_url, use_pkce } => {
            (auth_url, ResponseKind::Code, *use_pkce)
        }
        OAuth2Grant::Implicit { auth_url } => (auth_url, ResponseKind::Token, false),
        OAuth2Grant::ClientCredentials => {
            return Err(AuthorizeError::UnsupportedGrant {
                grant: "client credentials",
            });
        }
        OAuth2Grant::Password { .. } => {
            return Err(AuthorizeError::UnsupportedGrant { grant: "password" });
        }
    };
    let endpoint = checked_authorize_url(auth_url)?;
    let state = OAuthState::generate();
    let pkce = use_pkce.then(Pkce::generate);

    let mut listener = CallbackListener::bind_for(
        runtime,
        state.clone(),
        kind,
        auth.grant.is_legacy(),
        &options,
    )
    .await?;
    let redirect_uri = listener.redirect_uri();
    open_url(authorize_url(
        endpoint,
        auth,
        kind,
        &redirect_uri,
        &state,
        pkce.as_ref(),
    ));
    let callback = listener.wait().await?;
    drop(listener);

    let requested_scope = Some(auth.scope.clone()).filter(|scope| !scope.is_empty());
    match kind {
        ResponseKind::Code => {
            let code = callback
                .get("code")
                .ok_or(AuthorizeError::InvalidCallback {
                    reason: "it has no code",
                })?;
            let mut fields = vec![
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri.as_str()),
            ];
            if let Some(pkce) = &pkce {
                fields.push(("code_verifier", pkce.verifier()));
            }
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
            .map_err(AuthorizeError::Token)
        }
        ResponseKind::Token => token_from_callback(&callback, &clock, requested_scope),
    }
}

/// The authorize endpoint, refused unless it is https or plain http to a loopback IP
/// (the same rule as the token URL's), without userinfo or a fragment (RFC 6749 §3.1).
fn checked_authorize_url(auth_url: &str) -> Result<Url, AuthorizeError> {
    let url = Url::parse(auth_url.trim()).map_err(|_| AuthorizeError::InvalidAuthorizeUrl)?;
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(AuthorizeError::InvalidAuthorizeUrl);
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback_ip(&url) => Ok(url),
        "http" => Err(AuthorizeError::InsecureAuthorizeUrl),
        _ => Err(AuthorizeError::InvalidAuthorizeUrl),
    }
}

/// The URL the browser opens (RFC 6749 §4.1.1, §4.2.1, RFC 7636 §4.3). The configured
/// endpoint's own query is kept, minus any parameter this flow sets itself.
fn authorize_url(
    mut endpoint: Url,
    auth: &OAuth2Auth,
    kind: ResponseKind,
    redirect_uri: &Url,
    state: &OAuthState,
    pkce: Option<&Pkce>,
) -> Url {
    let kept: Vec<(String, String)> = endpoint
        .query_pairs()
        .filter(|(name, _)| !AUTHORIZE_PARAMETERS.contains(&name.as_ref()))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    endpoint.set_query(None);
    {
        let mut query = endpoint.query_pairs_mut();
        query.extend_pairs(kept.iter());
        query.append_pair("response_type", kind.response_type());
        query.append_pair("client_id", &auth.client_id);
        query.append_pair("redirect_uri", redirect_uri.as_str());
        if !auth.scope.is_empty() {
            query.append_pair("scope", &auth.scope);
        }
        if let Some(audience) = auth
            .audience
            .as_deref()
            .filter(|audience| !audience.is_empty())
        {
            query.append_pair("audience", audience);
        }
        query.append_pair("state", state.as_str());
        if let Some(pkce) = pkce {
            query.append_pair("code_challenge", pkce.challenge());
            query.append_pair("code_challenge_method", "S256");
        }
    }
    endpoint
}

/// The implicit grant's token, from the fragment the poster page sent back (§4.2.2). The
/// grant issues no refresh token, so one in the fragment is ignored.
fn token_from_callback(
    callback: &CallbackParams,
    clock: &impl Fn() -> OffsetDateTime,
    requested_scope: Option<String>,
) -> Result<TokenSet, AuthorizeError> {
    let access_token = callback
        .get("access_token")
        .ok_or(AuthorizeError::InvalidCallback {
            reason: "it has no access_token",
        })?;
    let expires_at = callback
        .get("expires_in")
        .and_then(|seconds| expires_in_seconds(&serde_json::Value::String(seconds.to_string())))
        .and_then(|seconds| clock().checked_add(time::Duration::seconds(seconds)));
    Ok(TokenSet {
        access_token: access_token.to_string(),
        token_type: callback.get("token_type").unwrap_or("Bearer").to_string(),
        expires_at,
        refresh_token: None,
        scope: callback
            .get("scope")
            .map(str::to_string)
            .or(requested_scope),
    })
}

/// The one-shot loopback listener. Dropping it closes the socket.
pub(crate) struct CallbackListener {
    #[cfg_attr(not(test), allow(dead_code))]
    address: SocketAddr,
    redirect_uri: Url,
    outcome: oneshot::Receiver<Result<CallbackParams, AuthorizeError>>,
    task: tokio::task::JoinHandle<()>,
}

impl CallbackListener {
    /// Bind `127.0.0.1:0` on `runtime` and wait, in the background, for the callback.
    #[cfg(test)]
    pub(crate) async fn bind(
        runtime: &tokio::runtime::Handle,
        expected_state: OAuthState,
        kind: ResponseKind,
        options: &AuthorizeOptions,
    ) -> Result<Self, AuthorizeError> {
        Self::bind_for(runtime, expected_state, kind, false, options).await
    }

    async fn bind_for(
        runtime: &tokio::runtime::Handle,
        expected_state: OAuthState,
        kind: ResponseKind,
        legacy: bool,
        options: &AuthorizeOptions,
    ) -> Result<Self, AuthorizeError> {
        let (address_sender, address_receiver) = oneshot::channel();
        let (outcome_sender, outcome) = oneshot::channel();
        let options = *options;
        let task = runtime.spawn(async move {
            // Loopback IPv4 only (RFC 8252 §7.3): never a wildcard address.
            let bound = match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await {
                Ok(listener) => listener.local_addr().map(|address| (listener, address)),
                Err(error) => Err(error),
            };
            let (listener, address) = match bound {
                Ok(bound) => bound,
                Err(error) => {
                    if address_sender.send(Err(error.kind())).is_err() {
                        // The flow was dropped while binding: nobody is waiting.
                    }
                    return;
                }
            };
            if address_sender.send(Ok(address)).is_err() {
                return;
            }
            let callback = Arc::new(Callback {
                expected_state,
                kind,
                legacy,
                host: address.to_string(),
                origin: format!("http://{address}"),
                outcome: Mutex::new(None),
            });
            let result = match tokio::time::timeout(
                options.timeout,
                serve(listener, callback, options.request_timeout),
            )
            .await
            {
                Ok(result) => result,
                Err(_elapsed) => Err(AuthorizeError::TimedOut),
            };
            if outcome_sender.send(result).is_err() {
                // The flow was dropped: nobody is waiting for the callback.
            }
        });
        let address = match address_receiver.await {
            Ok(Ok(address)) => address,
            Ok(Err(kind)) => {
                task.abort();
                return Err(AuthorizeError::Listener { kind });
            }
            Err(_canceled) => {
                task.abort();
                return Err(AuthorizeError::ListenerStopped);
            }
        };
        let Ok(redirect_uri) = Url::parse(&format!("http://{address}{CALLBACK_PATH}")) else {
            task.abort();
            return Err(AuthorizeError::Listener {
                kind: std::io::ErrorKind::InvalidData,
            });
        };
        Ok(Self {
            address,
            redirect_uri,
            outcome,
            task,
        })
    }

    #[cfg(test)]
    pub(crate) fn local_addr(&self) -> SocketAddr {
        self.address
    }

    /// `http://127.0.0.1:<port>/callback`.
    pub(crate) fn redirect_uri(&self) -> Url {
        self.redirect_uri.clone()
    }

    /// The callback, once the browser brought it, or why none came.
    async fn wait(&mut self) -> Result<CallbackParams, AuthorizeError> {
        match (&mut self.outcome).await {
            Ok(result) => result,
            Err(_canceled) => Err(AuthorizeError::ListenerStopped),
        }
    }
}

impl Drop for CallbackListener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What every connection of one listener shares.
struct Callback {
    expected_state: OAuthState,
    kind: ResponseKind,
    legacy: bool,
    /// `127.0.0.1:<port>`: the only `Host` answered.
    host: String,
    /// `http://127.0.0.1:<port>`: the only `Origin` a POST is taken from.
    origin: String,
    /// The one shot: set by the first callback, success or failure, with the number of
    /// the connection that delivered it — the flow ends once THAT connection has written
    /// its page, never when another one happens to finish first.
    outcome: Mutex<Option<(usize, Result<CallbackParams, AuthorizeError>)>>,
}

impl Callback {
    fn outcome(&self) -> MutexGuard<'_, Option<(usize, Result<CallbackParams, AuthorizeError>)>> {
        self.outcome
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Accept connections until one of them delivers the callback; return it once that
/// connection has written its response.
async fn serve(
    listener: tokio::net::TcpListener,
    callback: Arc<Callback>,
    request_timeout: Duration,
) -> Result<CallbackParams, AuthorizeError> {
    let mut connections = FuturesUnordered::new();
    let mut next_connection = 0usize;
    loop {
        tokio::select! {
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                match accepted {
                    Ok((stream, _peer)) => {
                        let connection = next_connection;
                        next_connection = next_connection.wrapping_add(1);
                        connections.push(serve_connection(
                            stream,
                            callback.clone(),
                            request_timeout,
                            connection,
                        ));
                    }
                    // A failing accept (out of file descriptors, say) tends to fail again
                    // at once: pause rather than spin on it.
                    Err(_error) => tokio::time::sleep(ACCEPT_RETRY_PAUSE).await,
                }
            }
            Some(finished) = connections.next(), if !connections.is_empty() => {
                let mut outcome = callback.outcome();
                if outcome.as_ref().is_some_and(|(taken_by, _)| *taken_by == finished)
                    && let Some((_, result)) = outcome.take()
                {
                    return result;
                }
            }
        }
    }
}

/// Serve one connection to its end; returns its number.
async fn serve_connection(
    stream: tokio::net::TcpStream,
    callback: Arc<Callback>,
    request_timeout: Duration,
    number: usize,
) -> usize {
    let service = service_fn(move |request: Request<Incoming>| {
        let callback = callback.clone();
        async move { Ok::<_, Infallible>(respond(request, &callback, number).await) }
    });
    let connection = http1::Builder::new()
        .keep_alive(false)
        .max_buf_size(MAX_REQUEST_HEAD_BYTES)
        .serve_connection(TokioIo::new(stream), service);
    match tokio::time::timeout(request_timeout, connection).await {
        // A connection that broke, sent garbage or took too long just ends; only a
        // complete callback request counts.
        Ok(Ok(())) | Ok(Err(_)) | Err(_) => {}
    }
    number
}

async fn respond(
    request: Request<Incoming>,
    callback: &Callback,
    connection: usize,
) -> Response<String> {
    let host_matches = request
        .headers()
        .get(header::HOST)
        .is_some_and(|host| host.as_bytes() == callback.host.as_bytes());
    if !host_matches {
        return page(StatusCode::BAD_REQUEST, Page::Failure, callback);
    }
    if request.uri().path() != CALLBACK_PATH {
        return page(StatusCode::NOT_FOUND, Page::NotFound, callback);
    }
    if callback.outcome().is_some() {
        return page(StatusCode::GONE, Page::Failure, callback);
    }
    let query = request.uri().query().unwrap_or_default().to_string();
    match (request.method(), callback.kind) {
        (&Method::GET, ResponseKind::Code) => consume(query.as_bytes(), callback, connection),
        (&Method::GET, ResponseKind::Token) => {
            // The token is in the fragment, which the browser does not send; only an
            // error comes back in the query (§4.2.2.1 allows either).
            if url::form_urlencoded::parse(query.as_bytes()).any(|(name, _)| name == "error") {
                consume(query.as_bytes(), callback, connection)
            } else {
                page(StatusCode::OK, Page::FragmentPoster, callback)
            }
        }
        (&Method::POST, ResponseKind::Token) => {
            let same_origin = request
                .headers()
                .get(header::ORIGIN)
                .is_some_and(|origin| origin.as_bytes() == callback.origin.as_bytes());
            if !same_origin {
                return page(StatusCode::FORBIDDEN, Page::Failure, callback);
            }
            match Limited::new(request.into_body(), MAX_CALLBACK_BODY_BYTES)
                .collect()
                .await
            {
                Ok(body) => consume(&body.to_bytes(), callback, connection),
                Err(_too_large_or_broken) => {
                    page(StatusCode::PAYLOAD_TOO_LARGE, Page::Failure, callback)
                }
            }
        }
        _ => page(StatusCode::METHOD_NOT_ALLOWED, Page::Failure, callback),
    }
}

/// Take the one shot with these callback parameters, and answer the browser.
fn consume(form: &[u8], callback: &Callback, connection: usize) -> Response<String> {
    let result = read_callback(form, callback);
    let succeeded = result.is_ok();
    {
        let mut outcome = callback.outcome();
        if outcome.is_some() {
            // Another connection took the shot first.
            return page(StatusCode::GONE, Page::Failure, callback);
        }
        *outcome = Some((connection, result));
    }
    if succeeded {
        page(StatusCode::OK, Page::Success, callback)
    } else {
        page(StatusCode::BAD_REQUEST, Page::Failure, callback)
    }
}

/// The callback's parameters, once its `state` is the one sent (RFC 6749 §4.1.2,
/// §4.1.2.1, §4.2.2, §4.2.2.1). The state is checked first: an error from a forged
/// callback is not the identity provider's.
fn read_callback(form: &[u8], callback: &Callback) -> Result<CallbackParams, AuthorizeError> {
    let mut params = BTreeMap::new();
    for (name, value) in url::form_urlencoded::parse(form) {
        if params
            .insert(name.into_owned(), value.into_owned())
            .is_some()
        {
            // RFC 6749 §3.1: parameters must not repeat; which copy counts is ambiguous.
            return Err(AuthorizeError::InvalidCallback {
                reason: "a parameter appears more than once",
            });
        }
    }
    let state_matches = params
        .get("state")
        .is_some_and(|state| callback.expected_state.matches(state));
    if !state_matches {
        return Err(AuthorizeError::StateMismatch);
    }
    if let Some(code) = params.get("error") {
        // Nothing secret went out in the authorize request but the state, which the
        // server echoes legitimately; it is masked from what is shown all the same.
        let secrets = SentSecrets::new(std::iter::once(callback.expected_state.as_str()));
        let error = sanitized_code(code, &secrets).unwrap_or_else(|| UNKNOWN_ERROR.to_string());
        let description = params
            .get("error_description")
            .and_then(|description| sanitized_description(description, &secrets))
            .filter(|description| !description.is_empty());
        return Err(AuthorizeError::Denied { error, description });
    }
    let params = CallbackParams(params);
    let (field, reason) = match callback.kind {
        ResponseKind::Code => ("code", "it has no code"),
        ResponseKind::Token => ("access_token", "it has no access_token"),
    };
    if params.get(field).is_none() {
        return Err(AuthorizeError::InvalidCallback { reason });
    }
    Ok(params)
}

/// The `error` code as `Debug` and `Display` print it: a registered one verbatim,
/// otherwise only its length.
fn log_safe_code(error: &str) -> String {
    if REGISTERED_ERROR_CODES.contains(&error) {
        error.to_string()
    } else {
        format!("unknown error, {} chars", error.chars().count())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Success,
    Failure,
    NotFound,
    FragmentPoster,
}

const SUCCESS_TEXT: &str = "Signed in. You can close this tab and return to Pustman.";
const FAILURE_TEXT: &str = "Sign-in did not complete. Return to Pustman for details.";
const LEGACY_NOTE: &str =
    "This sign-in used the legacy implicit grant. Prefer authorization code with PKCE.";

/// Reads the token from the URL fragment, drops it from the address bar and history, and
/// posts it to this same origin. Static: its hash is pinned in the page's CSP.
const FRAGMENT_POSTER_SCRIPT: &str = r#"(function () {
  var fragment = location.hash.slice(1);
  history.replaceState(null, "", location.pathname);
  var status = document.getElementById("status");
  function show(text) { status.textContent = text; }
  fetch("/callback", {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: fragment,
    credentials: "omit",
    cache: "no-store",
    referrerPolicy: "no-referrer"
  }).then(function (response) {
    show(response.ok
      ? "Signed in. You can close this tab and return to Pustman."
      : "Sign-in did not complete. Return to Pustman for details.");
  }, function () {
    show("Sign-in did not complete. Return to Pustman for details.");
  });
})();"#;

/// One static page. Nothing from the request reaches it.
fn page(status: StatusCode, page: Page, callback: &Callback) -> Response<String> {
    let legacy_note = if callback.legacy {
        format!("<p>{LEGACY_NOTE}</p>")
    } else {
        String::new()
    };
    let (body, content_security_policy) = match page {
        Page::Success => (html(&format!("<p>{SUCCESS_TEXT}</p>{legacy_note}")), None),
        Page::Failure => (html(&format!("<p>{FAILURE_TEXT}</p>")), None),
        Page::NotFound => (html("<p>Not found.</p>"), None),
        Page::FragmentPoster => (
            html(&format!(
                "<p id=\"status\">Finishing sign-in…</p>{legacy_note}\
                 <script>{FRAGMENT_POSTER_SCRIPT}</script>"
            )),
            Some(format!(
                "default-src 'none'; script-src 'sha256-{}'; connect-src 'self'; \
                 base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
                STANDARD.encode(Sha256::digest(FRAGMENT_POSTER_SCRIPT.as_bytes()))
            )),
        ),
    };
    let content_security_policy = content_security_policy.unwrap_or_else(|| {
        "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
            .to_string()
    });
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(value) = HeaderValue::from_str(&content_security_policy) {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }
    response
}

fn html(body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Pustman sign-in</title></head><body>{body}</body></html>"
    )
}

#[cfg(test)]
#[path = "oauth2_pkce_test_support.rs"]
pub(crate) mod oauth2_pkce_test_support;

#[cfg(test)]
#[path = "oauth2_pkce_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "oauth2_pkce_network_tests.rs"]
mod network_tests;
