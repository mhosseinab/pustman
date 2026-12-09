//! [`ReqwestTransport`]: a send that reaches a real server (PRD §5.1, REQ-HTTP-09/10).
//!
//! This is the only module that touches tokio. `reqwest` needs a tokio runtime, so the
//! exchange runs as a task on the [`tokio::runtime::Handle`] captured at construction —
//! the handle [`gpui_tokio::Tokio::handle`] takes from the runtime `gpui_tokio::init`
//! creates in the app. [`gpui_tokio::Tokio::spawn`] is not used directly because it
//! needs an `AppContext`, which a [`Transport::send`] never sees; a captured handle is
//! the alternative the `pustman-http-engine` skill names for exactly this case.
//!
//! Dropping the future [`Transport::send`] returns aborts the request: the task is
//! cancelled from [`AbortOnDrop`], the way dropping a `gpui_tokio::Tokio::spawn` task
//! cancels its tokio work.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use api_model::HttpVersion;
use futures::FutureExt;
use futures::StreamExt;
use futures::future::BoxFuture;
use reqwest::header::{
    ACCEPT, AUTHORIZATION, CONTENT_ENCODING, CONTENT_LANGUAGE, CONTENT_LENGTH, CONTENT_LOCATION,
    CONTENT_TYPE, COOKIE, HOST, HeaderName, HeaderValue, LOCATION, PROXY_AUTHORIZATION, TRAILER,
    TRANSFER_ENCODING, USER_AGENT,
};
use url::Url;

use crate::body::user_header_is_set;
use crate::client_identity::{ClientTls, SendTls};
use crate::cookie_transport;
use crate::cookies::CookieJar;
use crate::error::TransportError;
use crate::event_stream::{self, EventStream};
use crate::proxy::{self, ClientProxy, ProxyCredentials, Route};
use crate::request::{
    self, Header, MultipartField, MultipartValue, RequestBody, ResolvedRequest, SendSettings,
};
use crate::response::{
    NetworkInfo, RedirectHop, Response, ResponseBody, ResponseVersion, Timings, TlsInfo,
};
use crate::spill::{DEFAULT_SPILL_LIMIT, SpillWriter};
use crate::transport::Transport;

/// A transport that sends through a `reqwest` client on a tokio runtime.
///
/// A [`reqwest::Client`] pools connections and owns the TLS configuration, so the
/// settings one client can honour decide which client a send gets: one client per
/// settings key, built once and reused ([`client_for`]).
pub struct ReqwestTransport {
    /// The tokio runtime the sends run on.
    handle: tokio::runtime::Handle,
    clients: Arc<Mutex<HashMap<ClientKey, reqwest::Client>>>,
    /// How much of a response body stays in memory before the rest spills to a temp
    /// file (REQ-RESP-06).
    spill_limit: usize,
    /// The workspace cookie jar this transport applies and captures against, hop by hop
    /// (REQ-HTTP-08, `cookie_transport.rs`). `None` — the default — sends no cookies
    /// and captures none.
    cookie_jar: Option<Arc<Mutex<CookieJar>>>,
    /// Where a manual proxy's credentials are read from, at send time (REQ-HTTP-11).
    /// `None` — the default — fails a send whose proxy names credentials.
    secret_store: Option<Arc<dyn secrets::SecretStore>>,
}

impl fmt::Debug for ReqwestTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The cached keys name each client's settings and proxy address; credentials
        // print redacted (`ProxyCredentials`). The clients themselves are never
        // formatted: reqwest's `Debug` of a proxy prints its URL with the password.
        let mut keys: Vec<String> = lock(&self.clients)
            .keys()
            .map(|key| format!("{key:?}"))
            .collect();
        keys.sort();
        f.debug_struct("ReqwestTransport")
            .field("clients", &keys)
            .field("spill_limit", &self.spill_limit)
            .field("cookie_jar", &self.cookie_jar.is_some())
            .field("secret_store", &self.secret_store.is_some())
            .finish()
    }
}

impl ReqwestTransport {
    /// A transport that runs its sends on `handle`.
    ///
    /// In the app that handle is [`gpui_tokio::Tokio::handle`]`(cx)`, after
    /// `gpui_tokio::init(cx)`.
    pub fn new(handle: tokio::runtime::Handle) -> Self {
        Self {
            handle,
            clients: Arc::new(Mutex::new(HashMap::new())),
            spill_limit: DEFAULT_SPILL_LIMIT,
            cookie_jar: None,
            secret_store: None,
        }
    }

    /// The same transport, reading a manual proxy's credentials from `store` — the OS
    /// keychain in the app (REQ-HTTP-11). They are read once per send, on a blocking
    /// task, so a password changed in the keychain applies to the next send.
    pub fn with_secret_store(mut self, store: Arc<dyn secrets::SecretStore>) -> Self {
        self.secret_store = Some(store);
        self
    }

    /// The same transport, spilling response bodies over `limit` bytes to a temp file
    /// (REQ-RESP-06). The limit belongs to `RequestSettings` in a later change; until
    /// then this builder is how a send gets a different one (tests use a tiny limit).
    pub fn with_spill_limit(mut self, limit: usize) -> Self {
        self.spill_limit = limit;
        self
    }

    /// The same transport, applying and capturing cookies through `jar` — one workspace's
    /// shared [`CookieJar`] (REQ-HTTP-08), held the way `cookie_persistence` holds its
    /// store (`Arc<Mutex<_>>`). Every hop of a send consults it before going out and
    /// stores the hop's `Set-Cookie` after coming back, redirects included; reqwest's own
    /// cookie store stays off.
    pub fn with_cookie_jar(mut self, jar: Arc<Mutex<CookieJar>>) -> Self {
        self.cookie_jar = Some(jar);
        self
    }
}

impl Transport for ReqwestTransport {
    fn forget_proxy_clients(&self) {
        lock(&self.clients).retain(|key, _| !matches!(key.proxy, ClientProxy::Manual { .. }));
    }

    fn send(
        &self,
        request: ResolvedRequest,
    ) -> BoxFuture<'static, Result<Response, TransportError>> {
        // The client is built inside the spawned task, never here: building one loads
        // the system root certificate store, and `HttpClient::send` calls this on the
        // GPUI foreground (AGENTS.md › Rules › GPUI). This part is allocation only.
        let clients = Arc::clone(&self.clients);
        let handle = self.handle.clone();
        let spill_limit = self.spill_limit;
        let cookie_jar = self.cookie_jar.clone();
        let secret_store = self.secret_store.clone();
        async move {
            let task = handle.spawn(async move {
                let hop_clients = HopClients {
                    clients,
                    tls: SendTls::new(secret_store.clone()),
                    secret_store,
                    credentials: None,
                };
                execute(hop_clients, request, spill_limit, cookie_jar).await
            });
            match AbortOnDrop::new(task).join().await {
                Ok(outcome) => outcome,
                Err(join_error) if join_error.is_cancelled() => Err(TransportError::Cancelled),
                Err(join_error) => Err(TransportError::Io {
                    detail: interrupted_detail("The send was interrupted", &join_error),
                }),
            }
        }
        .boxed()
    }
}

/// The settings a [`reqwest::Client`] is built for (REQ-HTTP-09/10). Redirects are not
/// part of it: the client never follows them, so every send uses the same redirect
/// policy and [`execute`] walks the chain itself, hop by hop (REQ-NET-03). Nor is the
/// timeout: [`exchange`] applies it, because a client-wide timeout also covers the body
/// and would cut every event stream off after it (REQ-SSE-01).
///
/// The proxy is part of it (REQ-HTTP-11): one client per route, a manual proxy's
/// credentials keyed by their fingerprint, never their text (`ProxyCredentials`). So is
/// the TLS material (REQ-HTTP-10): the client certificate of the hop's host and the CA
/// bundle, keyed by fingerprint and file, never their contents (`client_identity`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ClientKey {
    http_version: HttpVersion,
    verify_tls: bool,
    proxy: ClientProxy,
    tls: ClientTls,
}

/// The clients one send picks from, hop by hop: each hop's route decides its client
/// (a redirect can leave or enter a `NO_PROXY` host), and a manual proxy's credentials
/// are read from the keychain once per send, at the first hop that needs them — as are
/// a client certificate and the CA bundle ([`SendTls`]).
struct HopClients {
    clients: Arc<Mutex<HashMap<ClientKey, reqwest::Client>>>,
    secret_store: Option<Arc<dyn secrets::SecretStore>>,
    credentials: Option<ProxyCredentials>,
    tls: SendTls,
}

impl HopClients {
    /// The client for a hop to `url`, and the route it takes.
    async fn client_for_hop(
        &mut self,
        settings: &SendSettings,
        url: &Url,
    ) -> Result<(reqwest::Client, Route), TransportError> {
        let route = proxy::route(settings, url)?;
        let proxy = match &route {
            Route::Direct => ClientProxy::Direct,
            Route::System => ClientProxy::System,
            Route::Manual(endpoint) => ClientProxy::Manual {
                endpoint: endpoint.clone(),
                credentials: self.credentials_for(settings).await?,
            },
        };
        let key = ClientKey {
            http_version: settings.http_version,
            verify_tls: settings.verify_tls,
            proxy,
            tls: self.tls.for_hop(settings, url).await?,
        };
        lock(&self.clients)
            .retain(|existing, _| existing.tls.identity_configured(&settings.network));
        Ok((client_for(&self.clients, key)?, route))
    }

    /// The manual proxy's credentials, when it names any.
    async fn credentials_for(
        &mut self,
        settings: &SendSettings,
    ) -> Result<Option<ProxyCredentials>, TransportError> {
        let api_model::ProxyMode::Manual {
            auth_secret: Some(secret),
            ..
        } = &settings.network.proxy.mode
        else {
            return Ok(None);
        };
        if self.credentials.is_none() {
            let read = proxy::read_credentials(self.secret_store.clone(), secret).await?;
            self.credentials = Some(read);
        }
        Ok(self.credentials.clone())
    }
}

/// The client for these settings, building it on first use. Runs on the tokio task
/// [`Transport::send`] spawns: building a client loads the system root certificate
/// store, and that file IO must stay off the thread driving the UI (AGENTS.md › Rules ›
/// GPUI).
fn client_for(
    clients: &Mutex<HashMap<ClientKey, reqwest::Client>>,
    key: ClientKey,
) -> Result<reqwest::Client, TransportError> {
    if let Some(client) = lock(clients).get(&key) {
        return Ok(client.clone());
    }
    let client = build_client(&key)?;
    let mut cached = lock(clients);
    // A rotated proxy password retires the client built with the old one, so no
    // cached client keeps holding a password the keychain no longer has; a replaced
    // client certificate or CA bundle retires every client built with the old one.
    cached.retain(|existing, _| {
        let stale_proxy = existing.http_version == key.http_version
            && existing.verify_tls == key.verify_tls
            && key.proxy.supersedes(&existing.proxy);
        !(stale_proxy || key.tls.supersedes(&existing.tls))
    });
    cached.insert(key, client.clone());
    Ok(client)
}

/// Build the client one settings key asks for.
fn build_client(key: &ClientKey) -> Result<reqwest::Client, TransportError> {
    // `Policy::none()` is what makes the redirect handling manual: the chain is walked
    // in `execute`, so every hop is recorded (REQ-NET-03). `tls_info(true)` attaches the
    // negotiated TLS version and the peer certificate to each response, which is all
    // `network_info` can read (REQ-NET-02, ADR-0003). No `.cookie_store(true)`: reqwest's
    // own cookie store stays off, because the jar is applied by hand per hop — redirect
    // hops included — and the `Cookie` header actually sent is part of the request record
    // (REQ-HTTP-08, REQ-NET-04, `cookie_transport.rs`).
    let mut builder = reqwest::Client::builder()
        .tls_info(true)
        .redirect(reqwest::redirect::Policy::none());
    builder = match key.http_version {
        HttpVersion::Auto => builder,
        HttpVersion::Http11 => builder.http1_only(),
        HttpVersion::Http2 => builder.http2_prior_knowledge(),
    };
    if !key.verify_tls {
        // REQ-HTTP-10: turning verification off is a per-request choice the UI flags,
        // and it covers the certificate and the host name it is issued for.
        builder = builder
            .tls_danger_accept_invalid_certs(true)
            .tls_danger_accept_invalid_hostnames(true);
    }
    let builder = key.tls.apply(key.proxy.apply(builder)?);
    // `Io` logs its `detail` as it finds it (`error.rs`), so the URL goes first here
    // too: reqwest's `Display` appends the resolved one (PRD §7).
    builder.build().map_err(|error| TransportError::Io {
        detail: format!("Could not build the HTTP client: {}", error.without_url()),
    })
}

/// One send, on the tokio runtime: walk the redirect chain by hand — one request per
/// hop, every hop recorded (REQ-NET-03) — then read the final body.
async fn execute(
    mut clients: HopClients,
    request: ResolvedRequest,
    spill_limit: usize,
    cookie_jar: Option<Arc<Mutex<CookieJar>>>,
) -> Result<Response, TransportError> {
    let settings = request.settings;
    let mut method = request.method;
    let mut url = request.url;
    let mut headers = request.headers;
    let auto_headers = request.auto_headers;
    let mut body = request.body;
    let auth_header_names = request.auth_header_names;
    let auth_in_body = request.auth_in_body;
    let mut chain: Vec<RedirectHop> = Vec::new();

    // Cookies are a per-send choice (REQ-HTTP-09 `disable_cookie_jar`): no jar lookup,
    // no capture. Every hop is a request of its own, so a jar with cookies applies and
    // captures per hop — that is what makes a redirect hop a full cookie exchange
    // (REQ-HTTP-08), never only the first request.
    let jar = cookie_jar
        .as_ref()
        .filter(|_jar| !settings.disable_cookie_jar);
    let mut applied_cookie: Option<Header> = None;

    loop {
        if let Some(jar) = jar {
            applied_cookie =
                cookie_transport::apply_cookie_header(&mut headers, applied_cookie, &url, jar);
        }
        let (client, route) = clients.client_for_hop(&settings, &url).await?;
        let hop_started = Instant::now();
        let hop = exchange(
            &client,
            &method,
            &url,
            &headers,
            &auto_headers,
            &body,
            &settings,
            spill_limit,
        )
        .await
        .map_err(|error| proxy::attribute_failure(error, &route, &url))?;
        let timing = hop_started.elapsed();
        if let Some(jar) = jar {
            cookie_transport::capture_cookies(jar, &url, &hop.headers);
        }

        if !settings.follow_redirects {
            return Ok(final_response(hop, chain));
        }
        let Some(location) = redirect_target(hop.status, &hop.headers, &url) else {
            // Not a redirect this transport follows: the response stands (a 3xx without
            // a usable `Location` renders like any other response).
            return Ok(final_response(hop, chain));
        };

        // REQ-HTTP-09 `follow_original_method`: 307/308 always resend the request as it
        // was, 303 always becomes GET, and 301/302 become GET only when the request did
        // not ask for its original method back. A body that leaves the method leaves the
        // request.
        // HEAD stays HEAD whatever the status: a 303 answers with "see other", and
        // turning a HEAD into a GET would download the very body HEAD avoids
        // (RFC 9110 §15.4.4).
        let keep_method = match hop.status.as_u16() {
            _ if method == api_model::Method::Head => true,
            307 | 308 => true,
            303 => false,
            _ => settings.follow_original_method,
        };
        // A body signed by the auth (OAuth 1.0 in the form body) is replayed as it is
        // by a 307/308: following one to another origin would hand that server the
        // signature. The redirect response stands instead.
        if auth_in_body && keep_method && url.origin() != location.origin() {
            return Ok(final_response(hop, chain));
        }

        // The hop is recorded before the limit is checked, so the chain of a
        // `TooManyRedirects` ends on the hop that could not be followed.
        chain.push(RedirectHop {
            method: method.clone(),
            url: url.clone(),
            status: hop.status.as_u16(),
            headers: hop.headers.clone(),
            location: Some(location.clone()),
            timing: Some(timing),
        });
        if chain.len() as u32 > settings.max_redirects {
            return Err(TransportError::TooManyRedirects { chain });
        }

        if !keep_method {
            method = api_model::Method::Get;
            body = RequestBody::None;
            // A content length that survives into the body-less GET announces bytes
            // it never sends, and servers wait for them; the content type named a body
            // that is gone, and so did the other payload headers (a chunked
            // `Transfer-Encoding` makes the server wait for chunks). The auto `Content-Type` goes with the body too:
            // [`exchange`] sends one only alongside a body.
            headers.retain(|header| {
                !header_name_is_one_of(
                    &header.name,
                    &[
                        CONTENT_LENGTH,
                        CONTENT_TYPE,
                        CONTENT_ENCODING,
                        CONTENT_LANGUAGE,
                        CONTENT_LOCATION,
                        TRANSFER_ENCODING,
                        TRAILER,
                    ],
                )
            });
        }
        // A hop is a new request: its headers are filtered against its own URL before
        // it goes out.
        headers = headers_for_redirect(headers, &url, &location, settings.keep_authorization);
        // The auth's other headers (SigV4's `X-Amz-*`, an API key's) carry a credential
        // too: they stop at a new origin's door like the cookies do. `keep_authorization`
        // covers only `Authorization`.
        if url.origin() != location.origin() {
            headers.retain(|header| {
                !auth_header_names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&header.name))
            });
        }
        url = location;
    }
}

/// One exchange on the wire: the response's status, version, headers and body, plus what
/// the transport could measure and observe of the connection (REQ-NET-01/02).
struct Exchange {
    status: reqwest::StatusCode,
    http_version: ResponseVersion,
    headers: Vec<Header>,
    body: ResponseBody,
    timings: Timings,
    network: Option<NetworkInfo>,
}

/// The response that ends the send: the last exchange, carrying the chain that reached
/// it (REQ-NET-03).
fn final_response(hop: Exchange, chain: Vec<RedirectHop>) -> Response {
    let reason = hop
        .status
        .canonical_reason()
        .unwrap_or_default()
        .to_string();
    Response {
        status: hop.status.as_u16(),
        reason,
        http_version: hop.http_version,
        headers: hop.headers,
        body: hop.body,
        timings: hop.timings,
        network: hop.network,
        redirects: chain,
    }
}

/// One request and its response, body read in full. The timeout is the request's: a
/// hop is a request of its own and gets the whole of it.
///
/// The timing phases (REQ-NET-01) are measured here, around `reqwest`'s own futures: the
/// clock starts when the request is handed to `reqwest` and stops when the body is in
/// hand. Phases inside that window — DNS, TCP connect, the TLS handshake — `reqwest`
/// does not report (ADR-0003), so they stay `None`: they are never estimated.
///
/// One argument per concern of a hop's request, plus the client and the two send-wide
/// knobs: bundling them into a struct would only hide which fields a redirect mutates.
#[allow(clippy::too_many_arguments)]
async fn exchange(
    client: &reqwest::Client,
    method: &api_model::Method,
    url: &Url,
    headers: &[Header],
    auto_headers: &[Header],
    body: &RequestBody,
    settings: &SendSettings,
    spill_limit: usize,
) -> Result<Exchange, TransportError> {
    let request = build_request(client, method, url, headers, auto_headers, body, settings).await?;

    // The request's timeout covers the whole hop — connect, head and body — except the
    // body of an event stream, which runs until the server closes it or the user stops it
    // (REQ-SSE-01). `tokio::time::timeout` treats a deadline too far to represent as none.
    let timed_out = || TransportError::Timeout {
        after: settings.timeout,
    };
    let started = Instant::now();
    let response = tokio::time::timeout(settings.timeout, client.execute(request))
        .await
        .map_err(|_elapsed| timed_out())?
        .map_err(|error| map_error(error, settings.timeout, url))?;
    let first_byte = started.elapsed();
    let status = response.status();
    let http_version = version_of(response.version());
    let headers_received = request::headers_from_map(response.headers());
    // The extensions carry the connection facts and go away with the response, so they
    // are read before the body consumes it.
    let network = network_info(&response, url, settings.verify_tls);
    if is_event_stream_response(&response) {
        // The body is never buffered or spilled: it streams into the session events
        // until the server closes it or the user stops it, so there is no download
        // phase to time and no total yet.
        let reopen = Reopen {
            client: client.clone(),
            method: method.clone(),
            url: url.clone(),
            headers: headers.to_vec(),
            auto_headers: auto_headers.to_vec(),
            body: body.clone(),
            settings: settings.clone(),
        };
        let body = open_event_stream(response, reopen);
        return Ok(Exchange {
            status,
            http_version,
            headers: headers_received,
            body,
            timings: Timings {
                first_byte: Some(first_byte),
                ..Timings::default()
            },
            network,
        });
    }
    let download_started = Instant::now();
    let remaining = settings.timeout.saturating_sub(started.elapsed());
    let body = tokio::time::timeout(
        remaining,
        read_body(response, spill_limit, settings.timeout, url),
    )
    .await
    .map_err(|_elapsed| timed_out())??;
    let download = download_started.elapsed();

    Ok(Exchange {
        status,
        http_version,
        headers: headers_received,
        body,
        timings: Timings {
            first_byte: Some(first_byte),
            download: Some(download),
            total: Some(started.elapsed()),
            ..Timings::default()
        },
        network,
    })
}

fn is_event_stream_response(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(event_stream::is_event_stream)
}

/// One hop's request, ready for [`reqwest::Client::execute`].
async fn build_request(
    client: &reqwest::Client,
    method: &api_model::Method,
    url: &Url,
    headers: &[Header],
    auto_headers: &[Header],
    body: &RequestBody,
    settings: &SendSettings,
) -> Result<reqwest::Request, TransportError> {
    let mut builder = client.request(method_of(method)?, url.clone());
    let mut user_content_type = None;
    for (position, header) in headers.iter().enumerate() {
        let (name, value) = header_of(header, position + 1)?;
        if name == CONTENT_TYPE {
            user_content_type = Some(value.clone());
        }
        builder = builder.header(name, value);
    }
    for (position, header) in wire_auto_headers(auto_headers, headers, body)
        .into_iter()
        .enumerate()
    {
        let (name, value) = header_of(header, position + 1)?;
        builder = builder.header(name, value);
    }
    let builder = body_on(builder, body).await?;
    let mut request = builder
        .build()
        .map_err(|error| map_error(error, settings.timeout, url))?;
    if let Some(value) = user_content_type
        && matches!(body, RequestBody::Multipart(_))
    {
        // `RequestBuilder::multipart` appends its boundary-carrying `Content-Type`, and
        // a `Content-Type` is a singleton field (RFC 9110 §5.3): the user's own type is
        // the only one sent — their choice, for their own body. A `multipart/*` type
        // without a boundary gets the body's own, or no server could split the parts.
        let generated = request
            .headers()
            .get_all(CONTENT_TYPE)
            .iter()
            .find(|candidate| *candidate != value)
            .cloned();
        let value = with_boundary(value, generated.as_ref());
        request.headers_mut().remove(CONTENT_TYPE);
        request.headers_mut().insert(CONTENT_TYPE, value);
    }
    Ok(request)
}

/// `user`, a `multipart/*` type that names no boundary, with the boundary parameter of
/// `generated` appended; any other `user` type as it is.
fn with_boundary(user: HeaderValue, generated: Option<&HeaderValue>) -> HeaderValue {
    let Ok(text) = user.to_str() else {
        return user;
    };
    let lower = text.to_ascii_lowercase();
    if !lower.trim_start().starts_with("multipart/") || lower.contains("boundary=") {
        return user;
    }
    let boundary = generated
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value
                .split(';')
                .map(str::trim)
                .find(|parameter| parameter.to_ascii_lowercase().starts_with("boundary="))
        });
    match boundary {
        Some(boundary) => HeaderValue::from_str(&format!(
            "{}; {boundary}",
            text.trim_end().trim_end_matches(';')
        ))
        .unwrap_or(user),
        None => user,
    }
}

/// What it takes to send an event stream's request again on a reconnect (REQ-SSE-03):
/// the final hop's request, as it went out. It holds the request's headers, so it is
/// never logged.
#[derive(Clone)]
struct Reopen {
    client: reqwest::Client,
    method: api_model::Method,
    url: Url,
    headers: Vec<Header>,
    auto_headers: Vec<Header>,
    body: RequestBody,
    settings: SendSettings,
}

impl Reopen {
    /// Send the request again with `last_event_id` as `Last-Event-ID`, and return the
    /// new event-stream response. An `Err` is the sentence the user reads.
    async fn send(self, last_event_id: String) -> Result<reqwest::Response, String> {
        let timeout = self.settings.timeout;
        let mut headers = self.headers;
        headers.retain(|header| !header.name.eq_ignore_ascii_case(LAST_EVENT_ID));
        if !last_event_id.is_empty() {
            headers.push(Header::new(LAST_EVENT_ID, last_event_id));
        }
        let request = build_request(
            &self.client,
            &self.method,
            &self.url,
            &headers,
            &self.auto_headers,
            &self.body,
            &self.settings,
        )
        .await
        .map_err(|error| error.user_message())?;
        let response = tokio::time::timeout(timeout, self.client.execute(request))
            .await
            .map_err(|_elapsed| TransportError::Timeout { after: timeout }.user_message())?
            .map_err(|error| map_error(error, timeout, &self.url).user_message())?;
        if !response.status().is_success() || !is_event_stream_response(&response) {
            return Err(format!(
                "The reconnect was answered with status {} instead of an event stream.",
                response.status().as_u16()
            ));
        }
        Ok(response)
    }
}

/// The header a reconnect resumes from (WHATWG HTML, "reestablish the connection").
const LAST_EVENT_ID: &str = "Last-Event-ID";

/// Hand `response`'s body to an [`EventStream`] and run its pump on this tokio runtime.
/// The pump ends — dropping the body, which closes the connection — when the server
/// closes the stream, when it is stopped, or when every handle to it is gone
/// (`event_stream.rs`). With the request's reconnect policy on, a drop reopens the
/// request through `reopen` instead of ending the stream. Must run inside the runtime,
/// as [`exchange`] does.
fn open_event_stream(response: reqwest::Response, reopen: Reopen) -> ResponseBody {
    let timeout = reopen.settings.timeout;
    let url = reopen.url.clone();
    let describe = move |error| map_error(error, timeout, &url).user_message();
    let policy = reopen.settings.sse_reconnect;
    // Not awaited and not aborted from here: the pump's own stop signal ends it.
    let stream = if policy.enabled {
        let mut first = Some(response);
        let (stream, pump) = EventStream::open_reconnecting(
            policy,
            move |last_event_id| {
                let first = first.take();
                let reopen = reopen.clone();
                async move {
                    let response = match first {
                        Some(response) => response,
                        None => reopen.send(last_event_id).await?,
                    };
                    Ok(response.bytes_stream())
                }
            },
            tokio::time::sleep,
            describe,
        );
        drop(tokio::spawn(pump));
        stream
    } else {
        let (stream, pump) = EventStream::open(response.bytes_stream(), describe);
        drop(tokio::spawn(pump));
        stream
    };
    ResponseBody::EventStream(stream)
}

/// The body of one hop, streamed as it arrives through a [`SpillWriter`] (REQ-RESP-06):
/// the first `spill_limit` bytes stay in memory and everything past them goes to a temp
/// file, so a huge download is never buffered whole (REQ-NFR-03). Every hop of a
/// redirect chain is read through this same path.
async fn read_body(
    response: reqwest::Response,
    spill_limit: usize,
    timeout: Duration,
    url: &Url,
) -> Result<ResponseBody, TransportError> {
    let mut writer = SpillWriter::new(spill_limit);
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| map_error(error, timeout, url))?;
        writer.push(&chunk).await.map_err(spill_error)?;
    }
    writer.into_body().await.map_err(spill_error)
}

/// A spill IO failure as a user-visible error (PRD §8.6 `Io`). The wording names the
/// operation and the `io::Error`'s own text, and nothing else: an `io::Error` from a
/// write or a create names no path, and the temp path, the resolved URL and the body
/// bytes must never reach `Io`'s unredacted `Debug` (PRD §7, `error.rs`).
fn spill_error(error: std::io::Error) -> TransportError {
    TransportError::Io {
        detail: format!("Could not store the response body: {error}"),
    }
}

/// The headers a redirect hop may carry over (REQ-HTTP-09). The Host belongs to the
/// hop's own URL, and `Authorization` crosses a hop only when the request asked for
/// that. A hop that changes scheme, host or port is a new ORIGIN: the cookies and the
/// proxy credentials stop at its door — the line reqwest's own redirect handling draws
/// (`remove_sensitive_headers`) — so one redirect cannot walk a credential to another
/// server or onto cleartext. `keep_authorization` is the one override, and only for
/// `Authorization`.
fn headers_for_redirect(
    mut headers: Vec<Header>,
    previous: &Url,
    next: &Url,
    keep_authorization: bool,
) -> Vec<Header> {
    // `Url::origin` is scheme, host and effective port — the boundary the redirect
    // credential rules key on.
    let cross_origin = previous.origin() != next.origin();
    headers.retain(|header| {
        if header_name_is_one_of(&header.name, &[HOST]) {
            return false;
        }
        if header_name_is_one_of(&header.name, &[AUTHORIZATION]) {
            return keep_authorization;
        }
        if cross_origin {
            return !header_name_is_one_of(&header.name, &[COOKIE, COOKIE2, PROXY_AUTHORIZATION]);
        }
        true
    });
    headers
}

/// `Cookie2`: [`reqwest::header`] carries a constant for every other name these rules
/// match but not this one (RFC 2965 is dead, the header still turns up).
const COOKIE2: HeaderName = HeaderName::from_static("cookie2");

/// Whether the header name — carrying the casing the user typed — is one of `names`.
/// Parsing yields a [`HeaderName`], whose equality is case-insensitive by construction
/// (RFC 9110 §5.1), and a name the wire format refuses never matches: [`exchange`]
/// rejects it before it can go out.
fn header_name_is_one_of(name: &str, names: &[HeaderName]) -> bool {
    HeaderName::from_bytes(name.as_bytes()).is_ok_and(|parsed| names.contains(&parsed))
}

/// Where a redirect points, when this one is worth following: a redirect status with a
/// `Location` that resolves against the hop's own URL (it may be relative).
fn redirect_target(status: reqwest::StatusCode, headers: &[Header], url: &Url) -> Option<Url> {
    if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = headers
        .iter()
        .find(|header| header_name_is_one_of(&header.name, &[LOCATION]))?;
    url.join(location.value.trim()).ok()
}

/// One header as `reqwest` takes it, `position` its 1-based place in its list. Neither
/// the name nor the value is echoed: variables resolve into header names too (PRD §7)
/// and `Io`'s `Debug` prints `detail` as it finds it (`error.rs`), so the message says
/// which header failed and nothing it held.
fn header_of(
    header: &Header,
    position: usize,
) -> Result<(HeaderName, HeaderValue), TransportError> {
    let name =
        HeaderName::from_bytes(header.name.as_bytes()).map_err(|error| TransportError::Io {
            detail: format!("header #{position} has an invalid name: {error}"),
        })?;
    let value = HeaderValue::from_str(&header.value).map_err(|error| TransportError::Io {
        detail: format!("header #{position} has an invalid value: {error}"),
    })?;
    Ok((name, value))
}

/// The auto headers that reach the wire, and only these: `Content-Type`, `User-Agent`
/// and `Accept`. `Host`, `Content-Length` and `Accept-Encoding` are listed for the UI
/// but left to hyper/reqwest: an explicit `Host` would go stale on a cross-host
/// redirect, an explicit `Content-Length` would lie for multipart framing, and an
/// explicit `Accept-Encoding` would override the encodings `reqwest` actually
/// decompresses. A user header of the same name wins, and a `Content-Type` goes only
/// with a body it describes — never the static `multipart/form-data`, because a
/// multipart body carries `RequestBuilder::multipart`'s boundary-carrying one instead.
fn wire_auto_headers<'a>(
    auto_headers: &'a [Header],
    user_headers: &[Header],
    body: &RequestBody,
) -> Vec<&'a Header> {
    auto_headers
        .iter()
        .filter(|header| header_name_is_one_of(&header.name, &[CONTENT_TYPE, USER_AGENT, ACCEPT]))
        .filter(|header| !user_header_is_set(user_headers, &header.name))
        .filter(|header| {
            !header_name_is_one_of(&header.name, &[CONTENT_TYPE])
                || matches!(body, RequestBody::Bytes(_) | RequestBody::File(_))
        })
        .collect()
}

/// Put the body on the request: its bytes as they are, a file read on tokio's blocking
/// pool (REQ-HTTP-05), or a multipart form built here — `reqwest::multipart::Form` is
/// not `Clone` and every redirect hop re-sends the body (REQ-NET-03).
async fn body_on(
    builder: reqwest::RequestBuilder,
    body: &RequestBody,
) -> Result<reqwest::RequestBuilder, TransportError> {
    match body {
        RequestBody::None => Ok(builder),
        RequestBody::Bytes(bytes) => Ok(builder.body(bytes.clone())),
        RequestBody::File(path) => Ok(builder.body(read_file(path).await?)),
        RequestBody::Multipart(fields) => Ok(builder.multipart(multipart_form(fields).await?)),
    }
}

/// The bytes of one body file, read on tokio's blocking pool — never on the thread
/// driving the UI — and a missing one is [`TransportError::FileNotFound`] (REQ-HTTP-05).
/// The one read a file body and a multipart file field share.
async fn read_file(path: &Path) -> Result<Vec<u8>, TransportError> {
    let read = tokio::task::spawn_blocking({
        let path = path.to_path_buf();
        move || std::fs::read(path)
    });
    match read.await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(TransportError::FileNotFound {
                path: path.display().to_string(),
            })
        }
        // The path stays out of the message: `Io` logs its detail and a path can
        // carry secret values (PRD §7).
        Ok(Err(error)) => Err(TransportError::Io {
            detail: format!("Could not read the body file: {error}"),
        }),
        Err(join_error) => Err(TransportError::Io {
            detail: interrupted_detail("Reading the body file was interrupted", &join_error),
        }),
    }
}

/// The multipart form of one hop's `form-data` body (REQ-HTTP-04): text parts as they
/// are, file parts from bytes [`read_file`] read, carrying the file's own name and the
/// content type the field set.
async fn multipart_form(
    fields: &[MultipartField],
) -> Result<reqwest::multipart::Form, TransportError> {
    let mut form = reqwest::multipart::Form::new();
    for (position, field) in fields.iter().enumerate() {
        let mut part = match &field.value {
            MultipartValue::Text(text) => reqwest::multipart::Part::text(text.clone()),
            MultipartValue::File(path) => {
                let mut part = reqwest::multipart::Part::bytes(read_file(path).await?);
                if let Some(name) = path.file_name() {
                    part = part.file_name(name.to_string_lossy().into_owned());
                }
                part
            }
        };
        if let Some(content_type) = &field.content_type {
            // The position is what finds the row in the UI; the invalid value never
            // reaches a log line (PRD §7).
            part = part
                .mime_str(content_type)
                .map_err(|_error| TransportError::Io {
                    detail: format!(
                        "form-data field #{} has an invalid content type",
                        position + 1
                    ),
                })?;
        }
        form = form.part(field.name.clone(), part);
    }
    Ok(form)
}

/// The verb as `reqwest` sends it. A custom token is validated as RFC 9110 by
/// `api_model::Method`, so this only fails on a token `http::Method` rejects.
fn method_of(method: &api_model::Method) -> Result<reqwest::Method, TransportError> {
    reqwest::Method::from_bytes(method.as_str().as_bytes()).map_err(|error| TransportError::Io {
        detail: format!("`{method}` is not a valid HTTP method: {error}"),
    })
}

/// The HTTP version the response arrived on (REQ-RESP-01).
fn version_of(version: reqwest::Version) -> ResponseVersion {
    match version {
        reqwest::Version::HTTP_10 => ResponseVersion::Http10,
        reqwest::Version::HTTP_11 => ResponseVersion::Http11,
        reqwest::Version::HTTP_2 => ResponseVersion::Http2,
        reqwest::Version::HTTP_3 => ResponseVersion::Http3,
        _ => ResponseVersion::Http11,
    }
}

/// What the connection behind a response reported (REQ-NET-02): the socket addresses
/// from the `HttpInfo` extension and the TLS facts from the `TlsInfo` one. `None` when
/// nothing was reported at all.
///
/// ALPN, the cipher suite and the peer certificate chain stay `None`: `reqwest` reports
/// none of them (ADR-0003), and guessing them from the negotiated HTTP version or from
/// what a server usually picks would be an estimate, not an observation.
fn network_info(response: &reqwest::Response, url: &Url, verify_tls: bool) -> Option<NetworkInfo> {
    let remote = response.remote_addr();
    let local = response
        .extensions()
        .get::<hyper_util::client::legacy::connect::HttpInfo>()
        .map(|info| info.local_addr().to_string());
    let tls = if url.scheme() == "https" {
        let reported = response
            .extensions()
            .get::<reqwest::tls::TlsInfo>()
            .and_then(|info| info.version())
            .and_then(tls_version_name);
        Some(TlsInfo {
            protocol: reported,
            cipher: None,
            certificates: None,
            verification_enabled: verify_tls,
        })
    } else {
        None
    };
    let info = NetworkInfo {
        remote_ip: remote.map(|address| address.ip().to_string()),
        remote_port: remote.map(|address| address.port()),
        local_address: local,
        alpn: None,
        tls,
    };
    (info.remote_ip.is_some() || info.local_address.is_some() || info.tls.is_some()).then_some(info)
}

/// The name of a TLS version `reqwest` reported. Its four constants are the whole set of
/// versions it can name; anything else is left unnamed rather than guessed.
fn tls_version_name(version: reqwest::tls::Version) -> Option<String> {
    if version == reqwest::tls::Version::TLS_1_3 {
        Some("TLS 1.3".to_string())
    } else if version == reqwest::tls::Version::TLS_1_2 {
        Some("TLS 1.2".to_string())
    } else if version == reqwest::tls::Version::TLS_1_1 {
        Some("TLS 1.1".to_string())
    } else if version == reqwest::tls::Version::TLS_1_0 {
        Some("TLS 1.0".to_string())
    } else {
        None
    }
}

/// Why the send failed, on the PRD §8.6 taxonomy. 4xx and 5xx never arrive here: they
/// are [`Response`]s.
fn map_error(error: reqwest::Error, timeout: Duration, url: &Url) -> TransportError {
    // `reqwest`'s `Display` appends the resolved URL, query values and path secrets
    // included (PRD §7), and `Tls.reason`/`Io.detail` print unredacted in `Debug`
    // (`error.rs`): the URL is dropped before any text from this error is scanned or
    // stringified. The chain below carries no other URL, so every element the marker
    // scan sees is URL-free — a TLS error's wording can still name the requested HOST,
    // and `tls_error_text` strips that where the reason is built.
    let error = error.without_url();
    if error.is_timeout() {
        return TransportError::Timeout { after: timeout };
    }
    // A DNS failure is never a handshake failure, so its kind decides before the TLS
    // wording is looked for — otherwise a failure whose text mentions TLS is misfiled.
    if error.is_dns() {
        return TransportError::Dns { host: host_of(url) };
    }
    // A TLS handshake fails while connecting, so it arrives looking like a connect
    // error and `is_connect` cannot decide first: the TLS evidence in the chain does.
    // It is asked of URL-free text, so a marker word in the resolved URL is never
    // evidence of a handshake failure.
    if let Some(reason) = tls_failure_reason(&error) {
        return TransportError::Tls { reason };
    }
    if let Some(detail) = protocol_failure_detail(&error) {
        return TransportError::Protocol { detail };
    }
    if error.is_connect() {
        return TransportError::Connect {
            address: authority_of(url),
        };
    }
    // What is left — a request that could not be built, a body that failed, a
    // decompression that failed — has no bucket of its own in §8.6 and lands in `Io`.
    TransportError::Io {
        detail: error.to_string(),
    }
}

/// The reason text of a TLS failure, when that is what this error is.
///
/// `reqwest` has no `is_tls()`, so the answer is asked of the errors inside it: the
/// `rustls` error in the chain (which `tokio-rustls` wraps in an `io::Error`), and the
/// wording rustls reports certificate and handshake failures with.
fn tls_failure_reason(error: &reqwest::Error) -> Option<String> {
    error_chain(error).into_iter().find_map(tls_error_text)
}

fn tls_error_text(error: &(dyn std::error::Error + 'static)) -> Option<String> {
    if error.downcast_ref::<rustls::Error>().is_some() {
        return Some(tls_reason(&error.to_string()));
    }
    // A `reqwest::Error`'s `Display` appends the URL it was sent to (PRD §7), so it is
    // never marker-scanned or stringified into `Tls.reason`: the wording of a real
    // handshake failure lives in the errors below it in the chain.
    if error.downcast_ref::<reqwest::Error>().is_some() {
        return None;
    }
    let text = error.to_string();
    const MARKERS: [&str; 3] = [
        "invalid peer certificate",
        "certificate not valid for name",
        "handshake",
    ];
    MARKERS
        .iter()
        .any(|marker| text.contains(*marker))
        .then(|| tls_reason(&text))
}

/// The reason text with any name or platform context stripped — two wordings become
/// static ones and no text from either survives. The rustls wording of a certificate
/// issued for another name repeats the REQUESTED server name (`NotValidForNameContext`
/// names it and the certificate's). The `Other` payloads — what rustls-platform-verifier
/// wraps OS trust errors in on macOS and Windows (`CertificateError::Other`, rendered
/// through the `Other(OtherError(..))` `Debug` fallback) and the `other error:` of
/// `Error::Other` — are opaque platform text that can embed the requested name too.
/// The requested name is resolved text that can carry a secret (PRD §7) while
/// `Tls.reason` prints unredacted in `Debug` (`error.rs`): no name survives this
/// function, and neither does the free text of rustls' `Error::General`. Every other
/// reason — `UnknownIssuer` and the rest — is kept as reported; none of them names a
/// host.
fn tls_reason(text: &str) -> String {
    const NAME_MISMATCH: &str = "certificate not valid for name";
    // macOS: rustls-platform-verifier maps `errSecHostNameMismatch` to the bare
    // `CertificateError::NotValidForName`, which renders as its variant name.
    const PLATFORM_NAME_MISMATCH: &str = "NotValidForName";
    const OTHER_PAYLOAD: &str = "Other(OtherError(";
    const OTHER_ERROR: &str = "other error: ";
    // rustls' `Error::General` carries free text, which the platform verifier fills with
    // whatever the OS reported: only the fact of the failure is kept.
    const GENERAL_ERROR: &str = "unexpected error: ";
    if text.contains(OTHER_PAYLOAD) || text.contains(OTHER_ERROR) {
        "the platform rejected the server certificate".to_string()
    } else if text.contains(GENERAL_ERROR) {
        "the TLS handshake failed with an unexpected error".to_string()
    } else if text.contains(NAME_MISMATCH) || text.contains(PLATFORM_NAME_MISMATCH) {
        "invalid peer certificate: certificate not valid for name".to_string()
    } else {
        text.to_string()
    }
}

/// The reason text of a response the HTTP layer could not make sense of — a malformed
/// response, or a version the peer does not speak (§8.6 `Protocol`).
fn protocol_failure_detail(error: &reqwest::Error) -> Option<String> {
    for candidate in error_chain(error) {
        if let Some(hyper_error) = candidate.downcast_ref::<hyper::Error>()
            && (hyper_error.is_parse()
                || hyper_error.is_parse_status()
                || hyper_error.is_parse_version_h2()
                || hyper_error.is_incomplete_message())
        {
            return Some(hyper_error.to_string());
        }
    }
    None
}

/// Every error reachable from `error`, including the one an `io::Error` wraps:
/// `io::Error::source` returns the source of the error it wraps, not the error itself.
fn error_chain(error: &reqwest::Error) -> Vec<&(dyn std::error::Error + 'static)> {
    let mut chain = Vec::new();
    let mut current = Some(error as &(dyn std::error::Error + 'static));
    while let Some(candidate) = current {
        chain.push(candidate);
        if let Some(io_error) = candidate.downcast_ref::<std::io::Error>()
            && let Some(wrapped) = io_error.get_ref()
        {
            chain.push(wrapped);
        }
        current = candidate.source();
    }
    chain
}

/// The host name a failure names (§8.6 `Dns`).
fn host_of(url: &Url) -> String {
    url.host_str().unwrap_or_default().to_string()
}

/// The host and port of a URL: the host and port a failure names (§8.6 `Connect`:
/// "Connection refused at 127.0.0.1:8080.") and what the `Host` auto header lists
/// (REQ-HTTP-03) — the port only when it is not the scheme's default. The userinfo is
/// left out: it carries credentials.
pub(crate) fn authority_of(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    }
}

/// The `Io` detail of a task that did not run to completion. tokio's `JoinError`
/// `Display` for a panicked task is "task N panicked with message …" — the panic
/// payload, which can carry resolved text (PRD §7), while `Io` prints `detail`
/// unredacted (`error.rs`). So the payload is never flattened into the detail: the
/// message is static and the kind says how the task ended. Anything deeper belongs to
/// the task error's own `source()` chain — never to a string a `Debug` prints.
fn interrupted_detail(message: &str, error: &tokio::task::JoinError) -> String {
    let kind = if error.is_panic() {
        "the task panicked"
    } else if error.is_cancelled() {
        "the task was cancelled"
    } else {
        "the task failed"
    };
    format!("{message}: {kind}")
}

/// Cancels the tokio task when the future driving it is dropped, which is what
/// [`Transport::send`] promises of its future.
struct AbortOnDrop<T> {
    task: tokio::task::JoinHandle<T>,
}

impl<T> AbortOnDrop<T> {
    fn new(task: tokio::task::JoinHandle<T>) -> Self {
        Self { task }
    }

    /// Wait for the task, still cancelling it if this future goes away first.
    async fn join(mut self) -> Result<T, tokio::task::JoinError> {
        (&mut self.task).await
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The lock of the client cache. A poisoned lock still holds usable state.
fn lock(
    clients: &Mutex<HashMap<ClientKey, reqwest::Client>>,
) -> MutexGuard<'_, HashMap<ClientKey, reqwest::Client>> {
    clients
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
#[path = "reqwest_transport_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tls_reason_platform_tests.rs"]
mod tls_reason_platform_tests;

#[cfg(test)]
#[path = "reqwest_transport_forget_tests.rs"]
mod forget_tests;

#[cfg(test)]
#[path = "reqwest_transport_auth_redirect_tests.rs"]
mod auth_redirect_tests;

#[cfg(test)]
#[path = "reqwest_transport_redirect_method_tests.rs"]
mod redirect_method_tests;

#[cfg(test)]
#[path = "reqwest_transport_redirect_arms_tests.rs"]
mod redirect_arms_tests;

#[cfg(test)]
#[path = "reqwest_transport_multipart_type_tests.rs"]
mod multipart_type_tests;

#[cfg(test)]
#[path = "reqwest_transport_body_auth_redirect_tests.rs"]
mod body_auth_redirect_tests;

#[cfg(test)]
#[path = "tls_reason_general_tests.rs"]
mod tls_reason_general_tests;
