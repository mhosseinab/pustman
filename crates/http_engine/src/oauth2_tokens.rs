//! OAuth 2.0 tokens at rest and at send time (REQ-HTTP-07, PRD §7).
//!
//! An obtained [`TokenSet`] lives in the OS keychain and nowhere else: one entry per
//! workspace, request and grant, its key derived by [`token_key`]. The keychain value is the
//! whole set as JSON, together with what it is bound to (below). Outside the keychain only a
//! [`TokenStatus`] is kept — the token type and when it expires — so the UI can say "valid
//! until …" without a keychain read and without ever holding token material.
//!
//! The key is never taken from the auth's `token_ref`: that reference is read from the
//! workspace's JSON, which a teammate can change through git, and following it would let a
//! pulled file point a request at another keychain entry. `api_model` drops it from
//! the effective auth, and [`token_key`] derives the key from the workspace key the app
//! computed for this installation, the request id and the grant. [`token_ref`] is the one
//! reference the UI may write back; anything else is ignored.
//!
//! A stored set is bound to where it may go, because everything that picks the token URL or
//! the API host is workspace text a teammate can change:
//! - the provider that issued it — the token URL's origin and the client id, recorded when
//!   it is saved. A request whose resolved token URL or client differs (another
//!   environment, or an edited workspace file) neither sends the token nor POSTs the
//!   refresh token anywhere: [`OAuthTokenMissing::IssuedForDifferentProvider`];
//! - the API origin it is for: the origin of the request it was obtained for
//!   ([`OAuth2Tokens::save_for_api`], what "Get new access token" saves through),
//!   or, for a set saved without one, the origin it was first sent to. A request whose
//!   URL reaches another origin does not get it: [`OAuthTokenMissing::BoundToDifferentApi`].
//!
//! Before a send, the stored set is loaded, checked and refreshed when it expires within
//! [`REFRESH_MARGIN`] on a task of its own that [`OAuth2Tokens`] owns, one per entry and
//! binding (single-flight): concurrent sends wait for the one task, and dropping a send —
//! Cancel, Send again — never drops a refresh mid-way, which would leave the keychain
//! holding a refresh token the provider already rotated out.
//!
//! Nothing here logs, prints or formats a token; [`OAuthTokenMissing`] names what is wrong
//! and how to fix it, never a value.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use api_model::{ItemId, OAuth2Auth, OAuth2Grant, SecretRef, SecretValues};
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::{BoxFuture, Shared};
use gpui::BackgroundExecutor;
use secrets::{SecretError, SecretKey, SecretStore, SecretValue};
use time::OffsetDateTime;
use url::Url;

use crate::oauth2_grants::{OAuthError, TokenNetwork, TokenSet, refresh_on_network};
use crate::oauth2_pkce::AuthorizeError;
use crate::pipeline::PipelineError;
use crate::request::ResolvedRequest;
use crate::request_auth::set_header;
use crate::transport::Transport;

/// What the keychain "workspace" of a token entry adds to the app's workspace key.
///
/// `Decision:` the workspace part is the installation's workspace key — the one secret
/// variables use (`pustman::scope_wiring::workspace_key`: the workspace id bound to the
/// folder it was opened from), carried by each send and obtain — the workspace its
/// editor is bound to (`HttpClient::send_request_recorded_in`'s `installation_key`) —
/// plus this suffix. Request ids are not unique across workspaces (a clone, a fork, a copied folder,
/// or a hostile workspace reusing a known id), and the key never contains `#`, so no
/// secret variable's entry can ever name a token entry or the reverse.
pub const OAUTH2_TOKEN_SUFFIX: &str = "#oauth2";

/// A token expiring within this long is refreshed before the send rather than sent to
/// fail mid-flight.
pub const REFRESH_MARGIN: time::Duration = time::Duration::seconds(30);

/// The keychain key of the token `request_id` obtained with `grant` in the workspace
/// whose installation key is `workspace_key` — nothing read from the workspace file (see
/// the module docs).
///
/// # Errors
///
/// [`SecretError::InvalidKey`] for an empty or malformed workspace key.
pub fn token_key(
    workspace_key: &str,
    request_id: &ItemId,
    grant: &OAuth2Grant,
) -> Result<SecretKey, SecretError> {
    if workspace_key.is_empty() {
        return Err(SecretError::InvalidKey {
            reason: "workspace_key is empty".to_string(),
        });
    }
    SecretKey::new(
        format!("{workspace_key}{OAUTH2_TOKEN_SUFFIX}"),
        request_id.to_string(),
        grant_name(grant),
    )
}

/// The `token_ref` the UI may store on the auth for this request and grant: it names the
/// entry [`token_key`] derives. The engine never reads a `token_ref`; this is only so a
/// saved workspace says where the token went.
///
/// # Errors
///
/// As [`token_key`].
pub fn token_ref(
    workspace_key: &str,
    request_id: &ItemId,
    grant: &OAuth2Grant,
) -> Result<SecretRef, SecretError> {
    token_key(workspace_key, request_id, grant).map(|key| SecretRef::new(key.account()))
}

fn grant_name(grant: &OAuth2Grant) -> &'static str {
    match grant {
        OAuth2Grant::AuthorizationCode { .. } => "authorization_code",
        OAuth2Grant::ClientCredentials => "client_credentials",
        OAuth2Grant::Password { .. } => "password",
        OAuth2Grant::Implicit { .. } => "implicit",
    }
}

/// `url`'s origin (`scheme://host:port`) as text. Text that is not a URL stands for
/// itself, so two different malformed token URLs never compare equal.
fn origin_of(url: &str) -> String {
    match Url::parse(url.trim()) {
        Ok(url) => url.origin().ascii_serialization(),
        Err(_) => url.trim().to_string(),
    }
}

/// The token endpoint a token set is bound to: the token URL without its userinfo,
/// query and fragment — origin AND path, so two tenants or realms on one host
/// (`/tenant-a/token`, `/tenant-b/token`) never share a token. Text that is not a URL
/// stands for itself.
fn token_endpoint_of(url: &str) -> String {
    match Url::parse(url.trim()) {
        Ok(url) => format!("{}{}", url.origin().ascii_serialization(), url.path()),
        Err(_) => url.trim().to_string(),
    }
}

/// Who issued a token set: the token endpoint and the client id.
#[derive(Clone, PartialEq, Eq)]
struct Provider {
    token_origin: String,
    client_id: String,
}

impl Provider {
    /// Whether a stored binding names the provider `auth` uses. A binding written by an
    /// older build holds the token URL's origin alone; it still matches that origin, and
    /// the next token saved for it is bound to the whole endpoint.
    fn matches(&self, auth: &OAuth2Auth) -> bool {
        let current = Provider::of(auth);
        self.client_id == current.client_id
            && (self.token_origin == current.token_origin
                || self.token_origin == origin_of(&auth.token_url))
    }

    fn of(auth: &OAuth2Auth) -> Self {
        Self {
            token_origin: token_endpoint_of(&auth.token_url),
            client_id: auth.client_id.clone(),
        }
    }
}

/// One keychain entry: the token set and what it is bound to.
struct StoredTokens {
    tokens: TokenSet,
    provider: Provider,
    /// The API origin the token was first sent to; `None` until its first use.
    api_origin: Option<String>,
}

/// Every text field of `auth` a refresh or token request reads, so `prepare` resolves
/// their `{{variables}}` — and fetches their secrets — exactly as for any auth field. One
/// list, read for the templates and written for the resolved copy.
pub(crate) fn fields_mut(auth: &mut OAuth2Auth) -> Vec<&mut String> {
    let mut fields = vec![
        &mut auth.token_url,
        &mut auth.client_id,
        &mut auth.client_secret,
        &mut auth.scope,
    ];
    fields.extend(auth.audience.as_mut());
    match &mut auth.grant {
        OAuth2Grant::AuthorizationCode { auth_url, .. } | OAuth2Grant::Implicit { auth_url } => {
            fields.push(auth_url);
        }
        OAuth2Grant::Password { username, password } => {
            fields.push(username);
            fields.push(password);
        }
        OAuth2Grant::ClientCredentials => {}
    }
    fields
}

/// What the UI may know about a stored token without the keychain: its type and expiry.
/// Holds no token material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenStatus {
    pub token_type: String,
    /// `None` when the server did not say: treated as not expiring.
    pub expires_at: Option<OffsetDateTime>,
}

impl TokenStatus {
    fn of(tokens: &TokenSet) -> Self {
        Self {
            token_type: tokens.token_type.clone(),
            expires_at: tokens.expires_at,
        }
    }

    /// Whether the token stops working within `margin` of `now`.
    pub fn expires_within(&self, now: OffsetDateTime, margin: time::Duration) -> bool {
        expires_within(self.expires_at, now, margin)
    }
}

fn expires_within(
    expires_at: Option<OffsetDateTime>,
    now: OffsetDateTime,
    margin: time::Duration,
) -> bool {
    // A `now + margin` past the representable range is no deadline at all.
    expires_at.is_some_and(|expires_at| {
        now.checked_add(margin)
            .is_some_and(|deadline| expires_at <= deadline)
    })
}

/// Why a send needing an OAuth 2.0 token stopped before anything went on the wire. Names
/// the problem and the fix, never a token, a URL, a key or a keychain id.
#[derive(Clone, PartialEq, thiserror::Error)]
pub enum OAuthTokenMissing {
    /// Nothing is stored for this request and grant in this workspace.
    #[error("No OAuth 2.0 token is stored for this request.")]
    NoToken,
    /// The stored token has expired and there is no refresh token to renew it with.
    #[error("The OAuth 2.0 access token has expired and there is no refresh token.")]
    Expired,
    /// The refresh request failed. The [`OAuthError`]'s own `Debug`/`Display` are
    /// log-safe.
    #[error("Refreshing the OAuth 2.0 access token failed: {0}")]
    RefreshFailed(OAuthError),
    /// The stored entry is not a usable token set: not ours, or a token or token type
    /// that cannot go in an `Authorization` header as it is.
    #[error("The stored OAuth 2.0 token cannot be used.")]
    Unusable,
    /// The stored token was issued for another token URL origin or client id than the
    /// request's auth now resolves to: it is neither sent nor refreshed there.
    #[error("The stored OAuth 2.0 token was issued for a different token URL or client.")]
    IssuedForDifferentProvider,
    /// The stored token is bound to another API origin than this request's URL: the one
    /// it was obtained for (or, for a set saved without one, first sent to).
    #[error("The stored OAuth 2.0 token belongs to a different API host.")]
    BoundToDifferentApi,
    /// The keychain could not be read or written. The [`SecretError`] is never kept: its
    /// text names keychain ids.
    #[error("The OS keychain could not be reached for the OAuth 2.0 token.")]
    Keychain,
}

impl fmt::Debug for OAuthTokenMissing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OAuthTokenMissing::NoToken => f.write_str("NoToken"),
            OAuthTokenMissing::Expired => f.write_str("Expired"),
            OAuthTokenMissing::RefreshFailed(error) => {
                f.debug_tuple("RefreshFailed").field(error).finish()
            }
            OAuthTokenMissing::Unusable => f.write_str("Unusable"),
            OAuthTokenMissing::IssuedForDifferentProvider => {
                f.write_str("IssuedForDifferentProvider")
            }
            OAuthTokenMissing::BoundToDifferentApi => f.write_str("BoundToDifferentApi"),
            OAuthTokenMissing::Keychain => f.write_str("Keychain"),
        }
    }
}

impl OAuthTokenMissing {
    /// What went wrong, for the UI; [`OAuthTokenMissing::suggested_fix`] says what to do.
    /// A failed refresh quotes [`OAuthError::user_message`], which may carry the identity
    /// provider's (scrubbed) description: for the UI, not for logs.
    pub fn user_message(&self) -> String {
        match self {
            OAuthTokenMissing::NoToken => "This request has no stored OAuth 2.0 token.".to_string(),
            OAuthTokenMissing::Expired => {
                "The OAuth 2.0 access token has expired and there is no refresh token to \
                 renew it with."
                    .to_string()
            }
            OAuthTokenMissing::RefreshFailed(error) => format!(
                "The OAuth 2.0 access token has expired and refreshing it failed. {}",
                error.user_message()
            ),
            OAuthTokenMissing::Unusable => "The stored OAuth 2.0 token cannot be sent in an \
                 Authorization header."
                .to_string(),
            OAuthTokenMissing::IssuedForDifferentProvider => "The stored OAuth 2.0 token was \
                 issued for a different token URL or client ID than this request now uses, \
                 so it was not sent or refreshed."
                .to_string(),
            OAuthTokenMissing::BoundToDifferentApi => "The stored OAuth 2.0 token was \
                 obtained for a different API host than this request targets, so it was not \
                 sent."
                .to_string(),
            OAuthTokenMissing::Keychain => {
                "The OS keychain could not be reached for the OAuth 2.0 token.".to_string()
            }
        }
    }

    /// What the user can do about it.
    pub fn suggested_fix(&self) -> &'static str {
        match self {
            OAuthTokenMissing::Keychain => "Unlock the OS keychain, then send again.",
            OAuthTokenMissing::NoToken
            | OAuthTokenMissing::Expired
            | OAuthTokenMissing::RefreshFailed(_)
            | OAuthTokenMissing::Unusable
            | OAuthTokenMissing::IssuedForDifferentProvider
            | OAuthTokenMissing::BoundToDifferentApi => {
                "Get an OAuth 2.0 access token for this request, then send again."
            }
        }
    }
}

/// Why "Get new access token" stored nothing. [`ObtainError::user_message`] is the text
/// the UI shows; `Debug` and `Display` carry no token, credential or server-provided
/// description and are log-safe.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ObtainError {
    /// The app has not set the workspace key the sends read tokens under, so a token
    /// saved now could never be found by a send. Nothing was requested.
    #[error("No workspace key is set for OAuth 2.0 tokens.")]
    NoWorkspaceKey,
    /// The request's effective auth is not OAuth 2.0.
    #[error("The request does not use OAuth 2.0.")]
    NotOAuth2,
    /// The request could not be prepared: a variable cycle or a URL that does not parse.
    #[error("{0}")]
    Prepare(PipelineError),
    /// The token endpoint refused or could not be reached (client credentials, password).
    #[error("{0}")]
    Grant(OAuthError),
    /// The browser sign-in failed (authorization code, implicit).
    #[error("{0}")]
    Browser(AuthorizeError),
    /// The keychain refused the token. The [`SecretError`] is not kept: its text names
    /// keychain ids.
    #[error("The OS keychain could not store the OAuth 2.0 token.")]
    Keychain,
}

impl ObtainError {
    /// What went wrong and what to do, for the UI. It may quote the identity provider's
    /// scrubbed `error_description`: for the UI, not for logs.
    pub fn user_message(&self) -> String {
        match self {
            ObtainError::NoWorkspaceKey => "Pustman cannot store an OAuth 2.0 token yet: no \
                 workspace key is set for this window, so a send could not find the token. \
                 Open the request from a workspace folder, then try again."
                .to_string(),
            ObtainError::NotOAuth2 => "This request does not use OAuth 2.0 auth. Choose \
                 OAuth 2.0 as the auth type, then try again."
                .to_string(),
            ObtainError::Prepare(PipelineError::Transport(error)) => format!(
                "Pustman could not prepare the request the token is for. {}",
                error.user_message()
            ),
            ObtainError::Prepare(PipelineError::Resolve(error)) => format!(
                "Pustman could not resolve the request the token is for: {error}. Check the \
                 variables this request references."
            ),
            ObtainError::Prepare(PipelineError::OAuthTokenMissing { reason }) => {
                reason.user_message()
            }
            ObtainError::Grant(error) => error.user_message(),
            ObtainError::Browser(error) => error.user_message(),
            ObtainError::Keychain => "The OS keychain could not store the OAuth 2.0 token. \
                 Unlock the keychain, then get a new access token."
                .to_string(),
        }
    }
}

/// One load-check-refresh in progress, shared by every send waiting on it.
type Flight = Shared<BoxFuture<'static, Result<TokenSet, OAuthTokenMissing>>>;

/// The send-time token registry: the keychain entries' [`TokenStatus`] outside the
/// keychain, and the load-check-refresh tasks in progress. One per `HttpClient`; shared
/// with the UI that obtains tokens, so a new token's status is known at once.
#[derive(Default)]
pub struct OAuth2Tokens {
    /// By keychain account. Token type and expiry only.
    status: Mutex<HashMap<String, TokenStatus>>,
    /// By keychain account and binding: removed by the task itself when it ends, so the
    /// map holds only what is in progress.
    flights: Mutex<HashMap<String, Flight>>,
    /// Held around each read-check-write of a keychain entry's binding (no await inside),
    /// so two first uses from different API origins cannot both record theirs.
    bindings: Mutex<()>,
}

impl fmt::Debug for OAuth2Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuth2Tokens").finish_non_exhaustive()
    }
}

/// A poisoned lock only means another thread panicked mid-update of a plain map; the
/// map is still a valid map.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Everything one load-check-refresh needs, owned: it runs on a task of its own.
struct TokenFetch {
    secrets: Arc<dyn SecretStore>,
    key: SecretKey,
    /// The resolved auth of the request being sent.
    auth: OAuth2Auth,
    /// The request's API origin.
    api_origin: String,
    transport: Arc<dyn Transport>,
    network: TokenNetwork,
    now: fn() -> OffsetDateTime,
}

impl OAuth2Tokens {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store `tokens` — obtained with the resolved `auth` — in the keychain under `key`,
    /// bound to `auth`'s token URL origin and client id, and remember their status. The
    /// API origin is recorded at the first send. Blocking keychain IO: call it off the
    /// foreground thread.
    ///
    /// # Errors
    ///
    /// The keychain's [`SecretError`]; nothing is remembered then. Its text names keychain
    /// ids, not the token.
    pub fn save(
        &self,
        secrets: &dyn SecretStore,
        key: &SecretKey,
        auth: &OAuth2Auth,
        tokens: &TokenSet,
    ) -> Result<TokenStatus, SecretError> {
        let stored = StoredTokens {
            tokens: tokens.clone(),
            provider: Provider::of(auth),
            api_origin: None,
        };
        self.store(secrets, key, &stored)
    }

    /// [`OAuth2Tokens::save`], bound at once to `api_origin` — the resolved URL origin of
    /// the request the token was obtained for — so a later send to any other origin is
    /// refused, and getting a new token is what rebinds it. Blocking keychain IO.
    ///
    /// # Errors
    ///
    /// As [`OAuth2Tokens::save`].
    pub fn save_for_api(
        &self,
        secrets: &dyn SecretStore,
        key: &SecretKey,
        auth: &OAuth2Auth,
        tokens: &TokenSet,
        api_origin: &str,
    ) -> Result<TokenStatus, SecretError> {
        let stored = StoredTokens {
            tokens: tokens.clone(),
            provider: Provider::of(auth),
            api_origin: Some(api_origin.to_string()),
        };
        self.store(secrets, key, &stored)
    }

    fn store(
        &self,
        secrets: &dyn SecretStore,
        key: &SecretKey,
        stored: &StoredTokens,
    ) -> Result<TokenStatus, SecretError> {
        secrets.set(key, &encode(stored))?;
        let status = TokenStatus::of(&stored.tokens);
        locked(&self.status).insert(key.account(), status.clone());
        Ok(status)
    }

    /// The status of the token stored under `key`, as last saved or refreshed through
    /// this registry. `None` when it has not seen one.
    pub fn status(&self, key: &SecretKey) -> Option<TokenStatus> {
        locked(&self.status).get(&key.account()).cloned()
    }

    /// Delete the token stored under `key` from the keychain and forget its status.
    ///
    /// # Errors
    ///
    /// The keychain's [`SecretError`].
    pub fn clear(&self, secrets: &dyn SecretStore, key: &SecretKey) -> Result<(), SecretError> {
        secrets.delete(key)?;
        locked(&self.status).remove(&key.account());
        Ok(())
    }

    /// The token set `fetch` may send: joined to the task already loading this entry
    /// for this binding, or a new one spawned on `executor`. The task is owned by the
    /// executor, not by the caller: dropping the caller never cancels a refresh.
    async fn fresh_token(
        self: &Arc<Self>,
        fetch: TokenFetch,
        executor: &BackgroundExecutor,
    ) -> Result<TokenSet, OAuthTokenMissing> {
        let provider = Provider::of(&fetch.auth);
        let flight_key = [
            fetch.key.account(),
            provider.token_origin,
            provider.client_id,
            fetch.api_origin.clone(),
        ]
        .join("\n");
        let flight = {
            let mut flights = locked(&self.flights);
            match flights.get(&flight_key) {
                Some(flight) => flight.clone(),
                None => {
                    let (sender, receiver) = oneshot::channel();
                    let this = self.clone();
                    let task_key = flight_key.clone();
                    executor
                        .spawn(async move {
                            let outcome = this.load_and_refresh(&fetch).await;
                            // Removed before the waiters hear: a send arriving after this
                            // starts afresh and reads what was just saved.
                            locked(&this.flights).remove(&task_key);
                            if sender.send(outcome).is_err() {
                                // Every waiting send was dropped; the keychain already
                                // holds the outcome.
                            }
                        })
                        .detach();
                    let flight: Flight = receiver
                        // The sender goes only with the task, which the executor drops
                        // only when it shuts down: nothing was read.
                        .map(|outcome| outcome.unwrap_or(Err(OAuthTokenMissing::Keychain)))
                        .boxed()
                        .shared();
                    flights.insert(flight_key, flight.clone());
                    flight
                }
            }
        };
        flight.await
    }

    /// Load the entry, check its binding against the request, record the API origin at
    /// first use, and refresh the set when it expires within [`REFRESH_MARGIN`].
    async fn load_and_refresh(&self, fetch: &TokenFetch) -> Result<TokenSet, OAuthTokenMissing> {
        let mut stored = {
            let _binding = locked(&self.bindings);
            let mut stored = load(fetch.secrets.as_ref(), &fetch.key)?;
            // Checked before anything goes anywhere: a token issued elsewhere is neither
            // sent nor refreshed with this request's token URL and client.
            if !stored.provider.matches(&fetch.auth) {
                return Err(OAuthTokenMissing::IssuedForDifferentProvider);
            }
            match &stored.api_origin {
                Some(origin) if *origin != fetch.api_origin => {
                    return Err(OAuthTokenMissing::BoundToDifferentApi);
                }
                Some(_) => {}
                None => {
                    stored.api_origin = Some(fetch.api_origin.clone());
                    self.store(fetch.secrets.as_ref(), &fetch.key, &stored)
                        .map_err(|_error| OAuthTokenMissing::Keychain)?;
                }
            }
            stored
        };
        locked(&self.status).insert(fetch.key.account(), TokenStatus::of(&stored.tokens));
        if !expires_within(stored.tokens.expires_at, (fetch.now)(), REFRESH_MARGIN) {
            return Ok(stored.tokens);
        }
        if stored
            .tokens
            .refresh_token
            .as_deref()
            .is_none_or(|token| token.is_empty())
        {
            return Err(OAuthTokenMissing::Expired);
        }
        let refreshed = refresh_on_network(
            &fetch.auth,
            &stored.tokens,
            fetch.transport.as_ref(),
            &fetch.network,
            fetch.now,
        )
        .await
        .map_err(OAuthTokenMissing::RefreshFailed)?;
        stored.tokens = refreshed;
        self.store(fetch.secrets.as_ref(), &fetch.key, &stored)
            .map_err(|_error| OAuthTokenMissing::Keychain)?;
        Ok(stored.tokens)
    }
}

/// Where a send's OAuth 2.0 token comes from: the client's registry, the installation's
/// workspace key, the send's keychain and transport, and the executor refreshes run on.
pub(crate) struct TokenSource {
    pub(crate) tokens: Arc<OAuth2Tokens>,
    /// The send's own workspace key. `None` (an editor bound to no workspace): nothing
    /// can be stored for it, so the send reports [`OAuthTokenMissing::NoToken`].
    pub(crate) workspace_key: Option<String>,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) transport: Arc<dyn Transport>,
    pub(crate) executor: BackgroundExecutor,
}

impl TokenSource {
    /// Put the token this request's OAuth 2.0 auth holds on `resolved`, as
    /// `Authorization: <token_type> <token>` — refreshed first when it is about to expire,
    /// over the request's own network settings — and register every token value in
    /// `secrets_used`, so History and the Console mask them wherever a server echoes them.
    ///
    /// `auth` is the resolved auth ([`crate::Prepared`]'s).
    ///
    /// # Errors
    ///
    /// [`OAuthTokenMissing`], with nothing put on the request.
    pub(crate) async fn apply(
        &self,
        request_id: &ItemId,
        auth: &OAuth2Auth,
        resolved: &mut ResolvedRequest,
        secrets_used: &mut SecretValues,
    ) -> Result<(), OAuthTokenMissing> {
        let workspace_key = self
            .workspace_key
            .as_deref()
            .ok_or(OAuthTokenMissing::NoToken)?;
        let key = token_key(workspace_key, request_id, &auth.grant)
            .map_err(|_error| OAuthTokenMissing::NoToken)?;
        let fetch = TokenFetch {
            secrets: self.secrets.clone(),
            key,
            auth: auth.clone(),
            api_origin: resolved.url.origin().ascii_serialization(),
            transport: self.transport.clone(),
            network: TokenNetwork {
                network: resolved.settings.network.clone(),
                proxy_bypass: resolved.settings.proxy_bypass,
            },
            now: OffsetDateTime::now_utc,
        };
        let token_set = self.tokens.fresh_token(fetch, &self.executor).await?;
        let authorization = authorization_value(&token_set)?;
        let refused = [token_set.access_token, authorization.clone()]
            .into_iter()
            .chain(token_set.refresh_token)
            .filter(|value| !secrets_used.insert(value.clone()))
            .count();
        if refused > 0 {
            // A count only. `refused_count` carries it to the user beside the send.
            log::warn!("{refused} OAuth 2.0 token value(s) are too short to mask");
        }
        set_header(resolved, "Authorization", authorization);
        Ok(())
    }
}

/// The entry stored under `key`.
fn load(secrets: &dyn SecretStore, key: &SecretKey) -> Result<StoredTokens, OAuthTokenMissing> {
    match secrets.get(key) {
        Ok(value) => decode(&value).ok_or(OAuthTokenMissing::Unusable),
        Err(SecretError::NotFound { .. }) => Err(OAuthTokenMissing::NoToken),
        Err(
            SecretError::UnusableSecret { .. }
            | SecretError::InvalidValue { .. }
            | SecretError::InvalidKey { .. },
        ) => Err(OAuthTokenMissing::Unusable),
        Err(SecretError::BackendUnavailable { .. }) => Err(OAuthTokenMissing::Keychain),
    }
}

/// The keychain value: the whole set and its binding as one JSON object, so a refresh
/// replaces access and refresh token together.
fn encode(stored: &StoredTokens) -> SecretValue {
    let tokens = &stored.tokens;
    let json = serde_json::json!({
        "access_token": tokens.access_token,
        "token_type": tokens.token_type,
        "expires_at": tokens.expires_at.map(OffsetDateTime::unix_timestamp),
        "refresh_token": tokens.refresh_token,
        "scope": tokens.scope,
        "token_origin": stored.provider.token_origin,
        "client_id": stored.provider.client_id,
        "api_origin": stored.api_origin,
    });
    SecretValue::new(json.to_string())
}

/// An entry without its binding is not ours, and is unusable.
fn decode(value: &SecretValue) -> Option<StoredTokens> {
    let json: serde_json::Value = serde_json::from_slice(value.expose().as_bytes()).ok()?;
    let text = |name: &str| json.get(name).and_then(serde_json::Value::as_str);
    let expires_at = match json.get("expires_at") {
        None | Some(serde_json::Value::Null) => None,
        Some(seconds) => Some(OffsetDateTime::from_unix_timestamp(seconds.as_i64()?).ok()?),
    };
    Some(StoredTokens {
        tokens: TokenSet {
            access_token: text("access_token")?.to_string(),
            token_type: text("token_type")?.to_string(),
            expires_at,
            refresh_token: text("refresh_token").map(str::to_string),
            scope: text("scope").map(str::to_string),
        },
        provider: Provider {
            token_origin: text("token_origin")?.to_string(),
            client_id: text("client_id")?.to_string(),
        },
        api_origin: text("api_origin").map(str::to_string),
    })
}

/// The `Authorization` value for `tokens`: `<token_type> <access_token>`.
///
/// Both parts are checked before they reach a header: the type must be an
/// RFC 9110 token (an auth scheme) and the access token a token68 (RFC 9110 §11.2), so a
/// server's answer can never inject a space, a CR/LF or a second field. A `bearer` type in
/// any case is sent as `Bearer` (RFC 6750 §1.1 compares it case-insensitively; some APIs
/// do not).
///
/// # Errors
///
/// [`OAuthTokenMissing::Unusable`] — naming no value — when either part fails.
pub fn authorization_value(tokens: &TokenSet) -> Result<String, OAuthTokenMissing> {
    let token_type = tokens.token_type.as_str();
    if !is_token(token_type) || !is_token68(&tokens.access_token) {
        return Err(OAuthTokenMissing::Unusable);
    }
    let scheme = if token_type.eq_ignore_ascii_case("bearer") {
        "Bearer"
    } else {
        token_type
    };
    Ok(format!("{scheme} {}", tokens.access_token))
}

/// RFC 9110 §5.6.2 `token`: one or more `tchar`.
fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

/// RFC 9110 §11.2 `token68`: `1*( ALPHA / DIGIT / "-" / "." / "_" / "~" / "+" / "/" ) *"="`.
fn is_token68(text: &str) -> bool {
    let body = text.trim_end_matches('=');
    !body.is_empty()
        && body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
}

#[cfg(test)]
#[path = "oauth2_tokens_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "oauth2_tokens_provider_binding_tests.rs"]
mod provider_binding_tests;
