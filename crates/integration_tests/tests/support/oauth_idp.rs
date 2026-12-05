//! A local OAuth 2.0 identity provider and a fake system browser for the OAuth
//! acceptance proofs: `oauth_pkce.rs` and `oauth_redaction.rs` both obtain their
//! tokens from it through the real `http_engine::oauth2_pkce::authorize`.
//!
//! The provider is strict where a real one is, so a passing flow proves the client did it
//! right:
//! - `GET /authorize` issues a code only for `response_type=code`, the registered client,
//!   a loopback `http://127.0.0.1:<port>/callback` redirect URI and an S256
//!   `code_challenge` (the plain method is refused), and redirects the browser back with
//!   the code and the caller's `state`;
//! - `POST /token` redeems a code once, only with its own redirect URI, the client's
//!   credentials and a `code_verifier` whose S256 is the code's challenge
//!   (RFC 7636 §4.6); `grant_type=refresh_token` rotates the refresh token;
//! - `GET /api/me` — the protected endpoint — answers 200 only to `Bearer <a token it
//!   issued and has not rotated out>`, echoing the `Authorization` it received the way an
//!   echo server does (the leak vector redaction must survive), and 401 otherwise.
//!
//! Tokens and codes carry `+`, `/` and `=`, so every encoder (base64, form and path
//! percent-encoding, JSON) rewrites them. Fixture values are obviously fake
//! (`.agents/rules/tests.md`).

// A test helper module: `clippy.toml` allows `expect` in `#[test]` fns only.
#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use sha2::{Digest as _, Sha256};
use tokio::net::TcpListener;
use url::Url;

/// The registered client.
pub const CLIENT_ID: &str = "pustman-desktop-example";
/// The confidential client's secret. Obviously fake, with characters encoders rewrite.
pub const CLIENT_SECRET: &str = "client-secret-REDACTED+example/=";
/// The protected endpoint's path.
pub const API_PATH: &str = "/api/me";
/// What the protected endpoint answers a valid token with, beside the echo.
pub const API_GREETING: &str = "hello from the protected endpoint";

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One code the provider issued and has not seen redeemed.
struct IssuedCode {
    challenge: String,
    redirect_uri: String,
}

/// One request to the token endpoint, as the provider received it.
#[derive(Clone, Debug)]
pub struct TokenRequest {
    /// The decoded form fields.
    pub fields: BTreeMap<String, String>,
    /// The `Authorization` header (client_secret_basic), if any.
    pub authorization: Option<String>,
    /// What the provider answered.
    pub status: u16,
}

impl TokenRequest {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.get(name).map(String::as_str)
    }
}

/// One request to the protected endpoint: the `Authorization` it carried and the answer.
#[derive(Clone, Debug)]
pub struct ApiRequest {
    pub authorization: Option<String>,
    pub status: u16,
}

#[derive(Default)]
struct IdpState {
    /// `None`: a public client, which must present no secret.
    client_secret: Option<String>,
    /// The lifetime of the tokens the code grant issues; refreshed ones get an hour.
    first_expires_in: u64,
    issued: u64,
    codes: HashMap<String, IssuedCode>,
    access_tokens: HashSet<String>,
    refresh_tokens: HashSet<String>,
    /// Every code issued, redeemed or not.
    issued_codes: Vec<String>,
    /// Every authorize request's `code_challenge`.
    challenges: Vec<String>,
    token_requests: Vec<TokenRequest>,
    api_requests: Vec<ApiRequest>,
}

impl IdpState {
    fn next(&mut self) -> u64 {
        self.issued += 1;
        self.issued
    }
}

/// The in-process provider, serving on `127.0.0.1:<port>` until the runtime shuts down.
pub struct TestIdp {
    base: Url,
    state: Arc<Mutex<IdpState>>,
}

impl TestIdp {
    /// Start a provider for [`CLIENT_ID`] on `runtime`. `client_secret: None` registers a
    /// public client. Tokens the code grant issues expire in `first_expires_in` seconds.
    pub fn start(
        runtime: &tokio::runtime::Runtime,
        client_secret: Option<&str>,
        first_expires_in: u64,
    ) -> Self {
        let listener = runtime
            .block_on(TcpListener::bind(("127.0.0.1", 0)))
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();
        let base = Url::parse(&format!("http://127.0.0.1:{port}")).expect("a valid URL");
        let state = Arc::new(Mutex::new(IdpState {
            client_secret: client_secret.map(str::to_string),
            first_expires_in,
            ..IdpState::default()
        }));
        let shared = Arc::clone(&state);
        runtime.spawn(async move {
            while let Ok((socket, _peer)) = listener.accept().await {
                let state = Arc::clone(&shared);
                tokio::spawn(async move {
                    let service = service_fn(move |request| {
                        let state = Arc::clone(&state);
                        async move { Ok::<_, Infallible>(handle(request, &state).await) }
                    });
                    if let Err(error) = http1::Builder::new()
                        .serve_connection(TokioIo::new(socket), service)
                        .await
                    {
                        eprintln!("test IdP connection ended: {error}");
                    }
                });
            }
        });
        Self { base, state }
    }

    fn url(&self, path: &str) -> String {
        self.base.join(path).expect("a valid path").to_string()
    }

    pub fn authorize_url(&self) -> String {
        self.url("/authorize")
    }

    pub fn token_url(&self) -> String {
        self.url("/token")
    }

    pub fn api_url(&self) -> String {
        self.url(API_PATH)
    }

    pub fn token_requests(&self) -> Vec<TokenRequest> {
        locked(&self.state).token_requests.clone()
    }

    pub fn api_requests(&self) -> Vec<ApiRequest> {
        locked(&self.state).api_requests.clone()
    }

    pub fn issued_codes(&self) -> Vec<String> {
        locked(&self.state).issued_codes.clone()
    }

    pub fn challenges(&self) -> Vec<String> {
        locked(&self.state).challenges.clone()
    }
}

async fn handle(request: Request<Incoming>, state: &Mutex<IdpState>) -> Response<Full<Bytes>> {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    match (method, path.as_str()) {
        (Method::GET, "/authorize") => authorize(&request, state),
        (Method::POST, "/token") => {
            let authorization = header_text(&request, header::AUTHORIZATION);
            let body = match request.into_body().collect().await {
                Ok(body) => body.to_bytes(),
                Err(_) => return reply(StatusCode::BAD_REQUEST, "unreadable body"),
            };
            token(&body, authorization, state)
        }
        (Method::GET, API_PATH) => api(header_text(&request, header::AUTHORIZATION), state),
        _ => reply(StatusCode::NOT_FOUND, "not found"),
    }
}

fn header_text(request: &Request<Incoming>, name: header::HeaderName) -> Option<String> {
    request
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

fn reply(status: StatusCode, body: impl Into<String>) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(body.into())));
    *response.status_mut() = status;
    response
}

fn json_reply(status: StatusCode, body: &serde_json::Value) -> Response<Full<Bytes>> {
    let mut response = reply(status, body.to_string());
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn oauth_error(code: &str) -> Response<Full<Bytes>> {
    json_reply(
        StatusCode::BAD_REQUEST,
        &serde_json::json!({ "error": code }),
    )
}

/// A redirect URI the provider accepts for a native app: plain http to the loopback IP on
/// any port, path `/callback` (RFC 8252 §7.3).
fn is_loopback_callback(redirect_uri: &str) -> bool {
    Url::parse(redirect_uri).is_ok_and(|url| {
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
            && url.path() == "/callback"
            && url.query().is_none()
    })
}

fn authorize(request: &Request<Incoming>, state: &Mutex<IdpState>) -> Response<Full<Bytes>> {
    let query: BTreeMap<String, String> =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    let get = |name: &str| query.get(name).map(String::as_str).unwrap_or_default();
    let redirect_uri = get("redirect_uri");
    if get("client_id") != CLIENT_ID || !is_loopback_callback(redirect_uri) {
        // RFC 6749 §4.1.2.1: never redirect to an unverified URI.
        return reply(StatusCode::BAD_REQUEST, "unknown client or redirect_uri");
    }
    let mut callback = Url::parse(redirect_uri).expect("checked above");
    let challenge = get("code_challenge");
    let refusal = if get("response_type") != "code" {
        Some("unsupported_response_type")
    } else if get("code_challenge_method") != "S256" || challenge.len() != 43 {
        Some("invalid_request")
    } else {
        None
    };
    let mut state_guard = locked(state);
    state_guard.challenges.push(challenge.to_string());
    match refusal {
        Some(error) => {
            callback.query_pairs_mut().append_pair("error", error);
        }
        None => {
            let code = format!("auth-code-REDACTED+example/{:04}=", state_guard.next());
            state_guard.codes.insert(
                code.clone(),
                IssuedCode {
                    challenge: challenge.to_string(),
                    redirect_uri: redirect_uri.to_string(),
                },
            );
            state_guard.issued_codes.push(code.clone());
            callback.query_pairs_mut().append_pair("code", &code);
        }
    }
    callback
        .query_pairs_mut()
        .append_pair("state", get("state"));
    let mut response = reply(StatusCode::FOUND, "");
    response.headers_mut().insert(
        header::LOCATION,
        header::HeaderValue::from_str(callback.as_str()).expect("a URL is a header value"),
    );
    response
}

/// The client credentials presented: form fields or `client_secret_basic`.
fn presented_client(
    fields: &BTreeMap<String, String>,
    authorization: Option<&str>,
) -> Option<(String, Option<String>)> {
    if let Some(credentials) = authorization.and_then(|value| value.strip_prefix("Basic ")) {
        let decoded = STANDARD.decode(credentials).ok()?;
        let decoded = String::from_utf8(decoded).ok()?;
        let (id, secret) = decoded.split_once(':')?;
        let unescape = |text: &str| -> String {
            url::form_urlencoded::parse(format!("v={text}").as_bytes())
                .next()
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default()
        };
        return Some((unescape(id), Some(unescape(secret))));
    }
    let id = fields.get("client_id")?.clone();
    let secret = fields
        .get("client_secret")
        .filter(|secret| !secret.is_empty())
        .cloned();
    Some((id, secret))
}

fn token(
    body: &[u8],
    authorization: Option<String>,
    state: &Mutex<IdpState>,
) -> Response<Full<Bytes>> {
    let fields: BTreeMap<String, String> = url::form_urlencoded::parse(body).into_owned().collect();
    let mut state = locked(state);
    let client_ok = presented_client(&fields, authorization.as_deref())
        .is_some_and(|(id, secret)| id == CLIENT_ID && secret == state.client_secret);
    let get = |name: &str| fields.get(name).map(String::as_str).unwrap_or_default();
    let answer = if !client_ok {
        Err("invalid_client")
    } else {
        match get("grant_type") {
            "authorization_code" => {
                // A code is redeemed once, whatever the outcome (RFC 6749 §4.1.2).
                match state.codes.remove(get("code")) {
                    Some(issued)
                        if issued.redirect_uri == get("redirect_uri")
                            && URL_SAFE_NO_PAD.encode(Sha256::digest(get("code_verifier")))
                                == issued.challenge =>
                    {
                        Ok(state.first_expires_in)
                    }
                    _ => Err("invalid_grant"),
                }
            }
            "refresh_token" => {
                if state.refresh_tokens.remove(get("refresh_token")) {
                    Ok(3600)
                } else {
                    Err("invalid_grant")
                }
            }
            _ => Err("unsupported_grant_type"),
        }
    };
    let response = match answer {
        Ok(expires_in) => {
            let serial = state.next();
            let access_token = format!("access-token-REDACTED+example/{serial:04}=");
            let refresh_token = format!("refresh-token-REDACTED+example/{serial:04}=");
            if get("grant_type") == "refresh_token" {
                // The old access token is rotated out with its refresh token.
                state.access_tokens.clear();
            }
            state.access_tokens.insert(access_token.clone());
            state.refresh_tokens.insert(refresh_token.clone());
            json_reply(
                StatusCode::OK,
                &serde_json::json!({
                    "access_token": access_token,
                    "token_type": "Bearer",
                    "expires_in": expires_in,
                    "refresh_token": refresh_token,
                    "scope": "profile",
                }),
            )
        }
        Err(code) => oauth_error(code),
    };
    state.token_requests.push(TokenRequest {
        fields,
        authorization,
        status: response.status().as_u16(),
    });
    response
}

fn api(authorization: Option<String>, state: &Mutex<IdpState>) -> Response<Full<Bytes>> {
    let mut state = locked(state);
    let valid = authorization
        .as_deref()
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| state.access_tokens.contains(token));
    let response = if valid {
        json_reply(
            StatusCode::OK,
            &serde_json::json!({
                "message": API_GREETING,
                "headers": { "Authorization": authorization },
            }),
        )
    } else {
        let mut response = reply(StatusCode::UNAUTHORIZED, "");
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer error=\"invalid_token\""),
        );
        response
    };
    state.api_requests.push(ApiRequest {
        authorization,
        status: response.status().as_u16(),
    });
    response
}

/// Where the fake browser ended up after following the provider's redirect.
#[derive(Clone, Debug)]
pub struct Visit {
    pub final_url: Url,
    pub status: u16,
    pub body: String,
}

/// A visit still under way: the page it reached, or why it reached none.
type PendingVisit = tokio::task::JoinHandle<Result<Visit, String>>;

/// The system browser `authorize`'s `open_url` hands the authorize URL to: it records the
/// URL and visits it, following the provider's redirect to the loopback callback the way
/// a real browser does. No page script runs (there is no browser engine).
#[derive(Clone, Default)]
pub struct FakeBrowser {
    opened: Arc<Mutex<Vec<Url>>>,
    visits: Arc<Mutex<Vec<PendingVisit>>>,
}

impl FakeBrowser {
    /// The `open_url` for `authorize`: visits run on `runtime`.
    pub fn opener(&self, runtime: tokio::runtime::Handle) -> impl FnOnce(Url) + use<> {
        let browser = self.clone();
        move |url: Url| {
            locked(&browser.opened).push(url.clone());
            let visit = runtime.spawn(visit(url));
            locked(&browser.visits).push(visit);
        }
    }

    /// The one authorize URL opened.
    pub fn only_opened(&self) -> Url {
        let opened = locked(&self.opened).clone();
        assert_eq!(opened.len(), 1, "exactly one authorize URL opened");
        opened.into_iter().next().expect("one URL")
    }

    /// Wait for every visit.
    pub async fn visits(&self) -> Vec<Visit> {
        let handles: Vec<_> = locked(&self.visits).drain(..).collect();
        let mut visits = Vec::new();
        for handle in handles {
            let visit = handle.await.expect("the visit task completes");
            visits.push(visit.expect("the browser reaches a page"));
        }
        visits
    }
}

async fn visit(url: Url) -> Result<Visit, String> {
    // No proxy: both the provider and the callback are on this machine.
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let final_url = response.url().clone();
    let status = response.status().as_u16();
    let body = response.text().await.map_err(|error| error.to_string())?;
    Ok(Visit {
        final_url,
        status,
        body,
    })
}

/// A tokio runtime for the provider, the browser and the real transport.
pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}
