//! A fake system browser for the authorization-code and implicit tests: it records
//! the authorize URL Pustman opened, and visits the loopback callback the way an identity
//! provider's redirect would make a real browser do.
//!
//! Fixture credentials are obviously fake (`.agents/rules/tests.md`).

use std::sync::{Arc, Mutex, MutexGuard};

use api_model::{ClientAuthentication, OAuth2Auth, OAuth2Grant};
use url::Url;

use crate::oauth2_grants::oauth2_test_support::{CLIENT_ID, CLIENT_SECRET};

pub(crate) const CODE: &str = "auth-code-REDACTED-example";

/// What the browser got back from one visit.
#[derive(Clone, Debug)]
pub(crate) struct Visit {
    /// `0` when the request did not complete.
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Visit {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The browser `open_url` hands the authorize URL to.
#[derive(Clone, Default)]
pub(crate) struct FakeBrowser {
    opened: Arc<Mutex<Vec<Url>>>,
    visits: Arc<Mutex<Vec<tokio::task::JoinHandle<Visit>>>>,
}

impl FakeBrowser {
    /// An `open_url` that records the authorize URL and then sends `respond(url)` — the
    /// request the identity provider's redirect would produce.
    pub(crate) fn opener(
        &self,
        respond: impl FnOnce(&Url) -> BrowserRequest + Send + 'static,
    ) -> impl FnOnce(Url) {
        let browser = self.clone();
        move |url: Url| {
            lock(&browser.opened).push(url.clone());
            let request = respond(&url);
            let visit = tokio::spawn(request.send());
            lock(&browser.visits).push(visit);
        }
    }

    /// Every authorize URL opened.
    pub(crate) fn opened(&self) -> Vec<Url> {
        lock(&self.opened).clone()
    }

    /// The one authorize URL opened.
    pub(crate) fn only_opened(&self) -> Url {
        let opened = self.opened();
        assert_eq!(opened.len(), 1, "exactly one authorize URL opened");
        opened[0].clone()
    }

    /// Wait for every visit and return what each got.
    pub(crate) async fn visits(&self) -> Vec<Visit> {
        let handles: Vec<_> = lock(&self.visits).drain(..).collect();
        let mut visits = Vec::new();
        for handle in handles {
            match handle.await {
                Ok(visit) => visits.push(visit),
                Err(error) => panic!("the visit task did not complete: {error}"),
            }
        }
        visits
    }
}

/// One request the fake browser sends to the loopback listener.
pub(crate) struct BrowserRequest {
    pub method: reqwest::Method,
    pub url: Url,
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<String>,
}

impl BrowserRequest {
    pub(crate) fn get(url: Url) -> Self {
        Self {
            method: reqwest::Method::GET,
            url,
            headers: Vec::new(),
            body: None,
        }
    }

    pub(crate) fn post(url: Url, body: impl Into<String>) -> Self {
        Self {
            method: reqwest::Method::POST,
            url,
            headers: vec![(
                "content-type",
                "application/x-www-form-urlencoded".to_string(),
            )],
            body: Some(body.into()),
        }
    }

    pub(crate) fn with_header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub(crate) async fn send(self) -> Visit {
        // No proxy: the callback is on this machine, and a proxy from the environment
        // would not reach it.
        let client = match reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            Ok(client) => client,
            Err(error) => return failed(error),
        };
        let mut builder = client.request(self.method, self.url);
        for (name, value) in self.headers {
            builder = builder.header(name, value);
        }
        if let Some(body) = self.body {
            builder = builder.body(body);
        }
        let response = match builder.send().await {
            Ok(response) => response,
            Err(error) => return failed(error),
        };
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let body = response.text().await.unwrap_or_default();
        Visit {
            status,
            headers,
            body,
        }
    }
}

fn failed(error: reqwest::Error) -> Visit {
    Visit {
        status: 0,
        headers: Vec::new(),
        body: error.to_string(),
    }
}

/// The value of query parameter `name` of `url`.
pub(crate) fn query(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

/// The authorize URL's `redirect_uri` with `params` as its query: where the identity
/// provider sends the browser back to.
pub(crate) fn callback(authorize_url: &Url, params: &[(&str, &str)]) -> Url {
    let Some(redirect_uri) = query(authorize_url, "redirect_uri") else {
        panic!("the authorize URL has no redirect_uri");
    };
    let mut url = match Url::parse(&redirect_uri) {
        Ok(url) => url,
        Err(error) => panic!("the redirect_uri is not a URL: {error}"),
    };
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params);
    }
    url
}

/// An authorization-code auth against `token_url`, authorizing at `auth_url`.
pub(crate) fn authorization_code(auth_url: &str, token_url: &str) -> OAuth2Auth {
    OAuth2Auth {
        grant: OAuth2Grant::AuthorizationCode {
            auth_url: auth_url.to_string(),
            use_pkce: true,
        },
        token_url: token_url.to_string(),
        client_id: CLIENT_ID.to_string(),
        client_secret: CLIENT_SECRET.to_string(),
        scope: "read write".to_string(),
        client_authentication: ClientAuthentication::Body,
        ..OAuth2Auth::default()
    }
}

/// An implicit-grant auth authorizing at `auth_url`.
pub(crate) fn implicit(auth_url: &str) -> OAuth2Auth {
    OAuth2Auth {
        grant: OAuth2Grant::Implicit {
            auth_url: auth_url.to_string(),
        },
        client_id: CLIENT_ID.to_string(),
        scope: "read".to_string(),
        ..OAuth2Auth::default()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
