//! A loopback OAuth 2.0 token endpoint for the grant tests: it records every
//! request and answers each with one scripted reply, so a test sees both what our engine
//! put on the wire and what it made of the identity provider's answer.
//!
//! Fixture credentials are obviously fake (`.agents/rules/tests.md`).

use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard};

use api_model::{ClientAuthentication, OAuth2Auth, OAuth2Grant};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::HeaderValue;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use time::OffsetDateTime;
use url::Url;

use crate::ReceivedRequest;
use crate::request::{self, Header};

pub(crate) const CLIENT_ID: &str = "client-id-example";
pub(crate) const CLIENT_SECRET: &str = "client-secret-REDACTED-example";
pub(crate) const USERNAME: &str = "user@example.test";
pub(crate) const PASSWORD: &str = "password-REDACTED-example";
pub(crate) const ACCESS_TOKEN: &str = "access-token-REDACTED-example";
pub(crate) const REFRESH_TOKEN: &str = "refresh-token-REDACTED-example";

/// The instant the injected clock reads.
pub(crate) fn fixed_now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

/// One scripted answer of the token endpoint.
#[derive(Clone)]
pub(crate) struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
    pub location: Option<&'static str>,
}

impl Reply {
    /// A JSON answer with `status`.
    pub(crate) fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: body.into(),
            location: None,
        }
    }
}

/// The RFC 6749 §5.1 example answer, with fixture tokens.
pub(crate) fn token_reply() -> Reply {
    Reply::json(
        200,
        format!(
            r#"{{"access_token":"{ACCESS_TOKEN}","token_type":"Bearer","expires_in":3600,"refresh_token":"{REFRESH_TOKEN}","scope":"read write"}}"#
        ),
    )
}

/// A loopback token endpoint answering every request with one [`Reply`].
pub(crate) struct Idp {
    url: Url,
    requests: Arc<Mutex<Vec<ReceivedRequest>>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl Idp {
    pub(crate) async fn start(reply: Reply) -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let url = Url::parse(&format!("http://{address}/oauth/token"))
            .map_err(|error| std::io::Error::other(format!("not a URL: {error}")))?;
        let requests = Arc::new(Mutex::new(Vec::new()));
        let records = requests.clone();
        let accept_task = tokio::spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    continue;
                };
                let records = records.clone();
                let reply = reply.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |request: Request<Incoming>| {
                        let records = records.clone();
                        let reply = reply.clone();
                        async move { handle(request, records, reply).await }
                    });
                    if let Err(_serve_error) = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await
                    {
                        // A client hanging up mid-request is normal in tests.
                    }
                });
            }
        });
        Ok(Self {
            url,
            requests,
            accept_task,
        })
    }

    /// The token endpoint: `http://127.0.0.1:<port>/oauth/token`.
    pub(crate) fn token_url(&self) -> String {
        self.url.to_string()
    }

    pub(crate) fn requests(&self) -> Vec<ReceivedRequest> {
        lock(&self.requests).clone()
    }

    /// The one request the endpoint received.
    pub(crate) fn only_request(&self) -> ReceivedRequest {
        let requests = self.requests();
        assert_eq!(requests.len(), 1, "exactly one token request");
        requests[0].clone()
    }
}

impl Drop for Idp {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn handle(
    request: Request<Incoming>,
    requests: Arc<Mutex<Vec<ReceivedRequest>>>,
    reply: Reply,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = request.into_parts();
    let body = match body.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_body_error) => Bytes::new(),
    };
    lock(&requests).push(ReceivedRequest {
        method: parts.method.to_string(),
        path_and_query: parts
            .uri
            .path_and_query()
            .map(|path_and_query| path_and_query.as_str().to_string())
            .unwrap_or_default(),
        headers: request::headers_from_map(&parts.headers),
        body: body.to_vec(),
    });
    let mut response = Response::new(Full::new(Bytes::from(reply.body)));
    *response.status_mut() = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::OK);
    response
        .headers_mut()
        .insert("content-type", HeaderValue::from_static(reply.content_type));
    if let Some(location) = reply.location {
        response
            .headers_mut()
            .insert("location", HeaderValue::from_static(location));
    }
    Ok(response)
}

fn lock(requests: &Mutex<Vec<ReceivedRequest>>) -> MutexGuard<'_, Vec<ReceivedRequest>> {
    requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A client-credentials auth against `token_url`.
pub(crate) fn client_credentials(
    token_url: &str,
    client_authentication: ClientAuthentication,
) -> OAuth2Auth {
    OAuth2Auth {
        grant: OAuth2Grant::ClientCredentials,
        token_url: token_url.to_string(),
        client_id: CLIENT_ID.to_string(),
        client_secret: CLIENT_SECRET.to_string(),
        scope: "read write".to_string(),
        client_authentication,
        ..OAuth2Auth::default()
    }
}

/// A password-grant auth against `token_url`.
pub(crate) fn password_grant(
    token_url: &str,
    client_authentication: ClientAuthentication,
) -> OAuth2Auth {
    OAuth2Auth {
        grant: OAuth2Grant::Password {
            username: USERNAME.to_string(),
            password: PASSWORD.to_string(),
        },
        ..client_credentials(token_url, client_authentication)
    }
}

/// The request's form fields, decoded, in order.
pub(crate) fn form(request: &ReceivedRequest) -> Vec<(String, String)> {
    url::form_urlencoded::parse(&request.body)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

/// The value of form field `name`, if sent.
pub(crate) fn field(request: &ReceivedRequest, name: &str) -> Option<String> {
    form(request)
        .into_iter()
        .find(|(field, _)| field == name)
        .map(|(_, value)| value)
}

/// The value of header `name`, if sent.
pub(crate) fn header(request: &ReceivedRequest, name: &str) -> Option<String> {
    request
        .headers
        .iter()
        .find(|header: &&Header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.clone())
}
