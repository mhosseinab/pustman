//! Edge cases of the OAuth 2.0 browser grants beyond the four tests: the
//! authorize URL, the listener's one shot and its defences, provider errors, timeouts,
//! cancellation and the legacy implicit grant. Fixture credentials are obviously fake
//! (`.agents/rules/tests.md`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::OAuth2Grant;
use tokio::io::AsyncWriteExt as _;
use url::Url;

use crate::ReqwestTransport;
use crate::oauth2_grants::oauth2_test_support::{ACCESS_TOKEN, Idp, fixed_now, token_reply};
use crate::oauth2_pkce::oauth2_pkce_test_support::{
    BrowserRequest, CODE, FakeBrowser, Visit, authorization_code, callback, implicit, query,
};
use crate::oauth2_pkce::{AuthorizeError, AuthorizeOptions, authorize_with};

const AUTHORIZE_URL: &str = "https://idp.example.test/authorize";

fn transport() -> ReqwestTransport {
    ReqwestTransport::new(tokio::runtime::Handle::current())
}

fn runtime() -> tokio::runtime::Handle {
    tokio::runtime::Handle::current()
}

/// An `open_url` that records the authorize URL and sends `requests(url)` one after the
/// other, the way a browser session would; `visits` gets what each got back.
fn sequential_browser(
    opened: Arc<Mutex<Option<Url>>>,
    visits: Arc<Mutex<Option<tokio::task::JoinHandle<Vec<Visit>>>>>,
    requests: impl FnOnce(&Url) -> Vec<BrowserRequest> + Send + 'static,
) -> impl FnOnce(Url) {
    move |url: Url| {
        let requests = requests(&url);
        *opened.lock().expect("lock") = Some(url);
        let task = tokio::spawn(async move {
            let mut visits = Vec::new();
            for request in requests {
                visits.push(request.send().await);
            }
            visits
        });
        *visits.lock().expect("lock") = Some(task);
    }
}

async fn take_visits(visits: &Mutex<Option<tokio::task::JoinHandle<Vec<Visit>>>>) -> Vec<Visit> {
    let task = visits
        .lock()
        .expect("lock")
        .take()
        .expect("the browser ran");
    task.await.expect("the browser task completes")
}

#[tokio::test]
async fn authorize_url_has_s256_challenge_fresh_state_and_no_duplicates() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = authorization_code(
        "https://idp.example.test/authorize?prompt=consent&state=stale&redirect_uri=https%3A%2F%2Fevil.example.test",
        &idp.token_url(),
    );
    let browser = FakeBrowser::default();
    let result = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        browser.opener(|url| BrowserRequest::get(callback(url, &[("error", "access_denied")]))),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await;
    assert!(
        matches!(result, Err(AuthorizeError::StateMismatch)),
        "{result:?}"
    );

    let url = browser.only_opened();
    assert_eq!(url.scheme(), "https");
    let names: Vec<String> = url
        .query_pairs()
        .map(|(name, _)| name.into_owned())
        .collect();
    for name in ["state", "redirect_uri", "code_challenge", "response_type"] {
        assert_eq!(
            names.iter().filter(|candidate| *candidate == name).count(),
            1,
            "{name} once in {names:?}"
        );
    }
    assert_eq!(
        query(&url, "prompt").as_deref(),
        Some("consent"),
        "other parameters kept"
    );
    let state = query(&url, "state").expect("a state");
    assert_ne!(state, "stale");
    assert!(state.len() >= 43, "at least 256 bits, base64url");
    assert_eq!(
        query(&url, "code_challenge_method").as_deref(),
        Some("S256")
    );
    assert_eq!(query(&url, "scope").as_deref(), Some("read write"));
    assert!(
        query(&url, "code_verifier").is_none(),
        "the verifier never leaves the app"
    );
    assert!(
        query(&url, "redirect_uri")
            .is_some_and(|uri| uri.starts_with("http://127.0.0.1:") && uri.ends_with("/callback"))
    );
    browser.visits().await;
}

#[tokio::test]
async fn authorize_url_must_be_https_or_loopback_ip() {
    for (auth_url, expected) in [
        (
            "http://idp.example.test/authorize",
            AuthorizeError::InsecureAuthorizeUrl,
        ),
        (
            "http://localhost:9000/authorize",
            AuthorizeError::InsecureAuthorizeUrl,
        ),
        (
            "ftp://idp.example.test/authorize",
            AuthorizeError::InvalidAuthorizeUrl,
        ),
        (
            "https://user:pass@idp.example.test/authorize",
            AuthorizeError::InvalidAuthorizeUrl,
        ),
        (
            "https://idp.example.test/authorize#x",
            AuthorizeError::InvalidAuthorizeUrl,
        ),
        ("", AuthorizeError::InvalidAuthorizeUrl),
    ] {
        let auth = authorization_code(auth_url, "https://idp.example.test/token");
        let browser = FakeBrowser::default();
        let result = authorize_with(
            &auth,
            &transport(),
            &runtime(),
            browser.opener(|url| BrowserRequest::get(url.clone())),
            AuthorizeOptions::default(),
            fixed_now,
        )
        .await;
        assert_eq!(result.err(), Some(expected), "{auth_url}");
        assert!(browser.opened().is_empty(), "{auth_url}: no browser opened");
    }
}

#[tokio::test]
async fn non_browser_grants_are_refused() {
    let mut auth = authorization_code(AUTHORIZE_URL, "https://idp.example.test/token");
    auth.grant = OAuth2Grant::ClientCredentials;
    let browser = FakeBrowser::default();
    let result = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        browser.opener(|url| BrowserRequest::get(url.clone())),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await;
    assert!(
        matches!(result, Err(AuthorizeError::UnsupportedGrant { .. })),
        "{result:?}"
    );
    assert!(browser.opened().is_empty());
}

#[tokio::test]
async fn provider_error_is_sanitized_and_no_code_is_exchanged() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = authorization_code(AUTHORIZE_URL, &idp.token_url());
    let browser = FakeBrowser::default();
    let long_description = format!("The user said no.\u{7}\n{}", "x".repeat(2000));
    let result = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        browser.opener(move |url| {
            let state = query(url, "state").unwrap_or_default();
            BrowserRequest::get(callback(
                url,
                &[
                    ("error", "access_denied"),
                    ("error_description", &long_description),
                    ("code", CODE),
                    ("state", &state),
                ],
            ))
        }),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await;

    let Err(error) = result else {
        panic!("a refusal, not a token");
    };
    let AuthorizeError::Denied {
        error: code,
        description,
    } = &error
    else {
        panic!("{error:?}");
    };
    assert_eq!(code, "access_denied");
    let description = description.as_deref().expect("a description");
    assert!(description.starts_with("The user said no."));
    assert!(
        !description.chars().any(char::is_control),
        "{description:?}"
    );
    assert!(description.chars().count() <= 301, "capped");
    let debug = format!("{error:?} {error}");
    assert!(!debug.contains("The user said no"), "{debug}");
    assert!(idp.requests().is_empty(), "nothing exchanged");

    let visits = browser.visits().await;
    assert_eq!(visits[0].status, 400);
    assert!(
        !visits[0].body.contains("The user said no"),
        "nothing reflected"
    );
}

#[tokio::test]
async fn other_paths_and_foreign_hosts_do_not_consume_the_callback() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = authorization_code(AUTHORIZE_URL, &idp.token_url());
    let opened = Arc::new(Mutex::new(None));
    let visits = Arc::new(Mutex::new(None));
    let tokens = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        sequential_browser(opened.clone(), visits.clone(), |url| {
            let state = query(url, "state").unwrap_or_default();
            let good = callback(url, &[("code", CODE), ("state", &state)]);
            let mut favicon = good.clone();
            favicon.set_path("/favicon.ico");
            let rebound =
                BrowserRequest::get(good.clone()).with_header("host", "attacker.example.test");
            vec![
                BrowserRequest::get(favicon),
                rebound,
                BrowserRequest::get(good),
            ]
        }),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await
    .expect("the real callback still counts");
    assert_eq!(tokens.access_token, ACCESS_TOKEN);

    let visits = take_visits(&visits).await;
    let statuses: Vec<u16> = visits.iter().map(|visit| visit.status).collect();
    assert_eq!(statuses, vec![404, 400, 200]);
    for visit in &visits {
        assert_eq!(visit.header("cache-control"), Some("no-store"));
        assert_eq!(visit.header("referrer-policy"), Some("no-referrer"));
        assert!(
            visit
                .header("content-security-policy")
                .is_some_and(|policy| policy.starts_with("default-src 'none'")
                    && !policy.contains("script-src")),
            "no script on code-grant pages"
        );
        assert!(!visit.body.contains(CODE));
    }
    assert_eq!(idp.requests().len(), 1);
}

#[tokio::test]
async fn duplicated_parameters_are_rejected() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = authorization_code(AUTHORIZE_URL, &idp.token_url());
    let browser = FakeBrowser::default();
    let result = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        browser.opener(|url| {
            let state = query(url, "state").unwrap_or_default();
            BrowserRequest::get(callback(
                url,
                &[("code", CODE), ("code", "second-code"), ("state", &state)],
            ))
        }),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await;
    assert!(
        matches!(result, Err(AuthorizeError::InvalidCallback { .. })),
        "{result:?}"
    );
    assert!(idp.requests().is_empty());
    browser.visits().await;
}

#[tokio::test]
async fn flow_times_out_when_the_browser_never_comes_back() {
    let auth = authorization_code(AUTHORIZE_URL, "https://idp.example.test/token");
    let result = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        |_url| {},
        AuthorizeOptions {
            timeout: Duration::from_millis(200),
            ..AuthorizeOptions::default()
        },
        fixed_now,
    )
    .await;
    assert_eq!(result.err(), Some(AuthorizeError::TimedOut));
}

#[tokio::test]
async fn idle_connection_does_not_hold_the_callback() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = authorization_code(AUTHORIZE_URL, &idp.token_url());
    let browser = FakeBrowser::default();
    let idle = Arc::new(Mutex::new(Vec::new()));
    let held = idle.clone();
    let tokens = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        browser.opener(move |url| {
            let redirect = Url::parse(&query(url, "redirect_uri").unwrap_or_default())
                .expect("a redirect URI");
            let address = format!(
                "127.0.0.1:{}",
                redirect.port().expect("the redirect has a port")
            );
            // Slowloris: connections that send part of a head and then nothing.
            let stalls = (0..4)
                .map(|_| {
                    let address = address.clone();
                    tokio::spawn(async move {
                        let mut stream = tokio::net::TcpStream::connect(address).await.ok()?;
                        stream.write_all(b"GET /callback?co").await.ok()?;
                        Some(stream)
                    })
                })
                .collect::<Vec<_>>();
            held.lock().expect("lock").extend(stalls);
            let state = query(url, "state").unwrap_or_default();
            BrowserRequest::get(callback(url, &[("code", CODE), ("state", &state)]))
        }),
        AuthorizeOptions {
            timeout: Duration::from_secs(20),
            request_timeout: Duration::from_millis(500),
        },
        fixed_now,
    )
    .await
    .expect("the callback gets through");
    assert_eq!(tokens.access_token, ACCESS_TOKEN);
    browser.visits().await;
}

#[tokio::test]
async fn dropping_the_flow_closes_the_listener() {
    let auth = authorization_code(AUTHORIZE_URL, "https://idp.example.test/token");
    let browser = FakeBrowser::default();
    let transport = transport();
    let runtime = runtime();
    let flow = authorize_with(
        &auth,
        &transport,
        &runtime,
        browser.opener(|url| BrowserRequest::get(url.clone())),
        AuthorizeOptions::default(),
        fixed_now,
    );
    let outcome = tokio::time::timeout(Duration::from_millis(200), flow).await;
    assert!(outcome.is_err(), "the flow was still waiting");
    browser.visits().await;

    let redirect = query(&browser.only_opened(), "redirect_uri").expect("a redirect");
    let redirect = Url::parse(&redirect).expect("a URL");
    // The abort lands on the runtime's next turn.
    tokio::task::yield_now().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let address = format!("127.0.0.1:{}", redirect.port().expect("a port"));
    assert!(
        tokio::net::TcpStream::connect(address).await.is_err(),
        "nothing listens once the flow is gone"
    );
}

#[tokio::test]
async fn implicit_grant_reads_the_fragment_through_the_poster_page() {
    let auth = implicit(AUTHORIZE_URL);
    assert!(auth.grant.is_legacy());
    let opened = Arc::new(Mutex::new(None));
    let visits = Arc::new(Mutex::new(None));
    let tokens = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        sequential_browser(opened.clone(), visits.clone(), |url| {
            let state = query(url, "state").unwrap_or_default();
            let page = callback(url, &[]);
            let origin = page.origin().ascii_serialization();
            let fragment = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("access_token", ACCESS_TOKEN)
                .append_pair("token_type", "bearer")
                .append_pair("expires_in", "600")
                .append_pair("refresh_token", "refresh-token-REDACTED-example")
                .append_pair("state", &state)
                .finish();
            vec![
                BrowserRequest::get(page.clone()),
                // A page elsewhere posting to the listener is refused unconsumed.
                BrowserRequest::post(page.clone(), fragment.clone())
                    .with_header("origin", "https://attacker.example.test"),
                BrowserRequest::post(page, fragment).with_header("origin", origin),
            ]
        }),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await
    .expect("the fragment's token comes back");

    assert_eq!(tokens.access_token, ACCESS_TOKEN);
    assert_eq!(tokens.token_type, "bearer");
    assert_eq!(
        tokens.expires_at,
        Some(fixed_now() + time::Duration::seconds(600))
    );
    assert_eq!(tokens.refresh_token, None, "the implicit grant issues none");
    assert!(!format!("{tokens:?}").contains(ACCESS_TOKEN));

    let url = opened.lock().expect("lock").clone().expect("opened");
    assert_eq!(query(&url, "response_type").as_deref(), Some("token"));
    assert!(query(&url, "code_challenge").is_none());

    let visits = take_visits(&visits).await;
    let statuses: Vec<u16> = visits.iter().map(|visit| visit.status).collect();
    assert_eq!(statuses, vec![200, 403, 200]);
    let poster = &visits[0];
    assert!(poster.body.contains("<script>"));
    assert!(poster.body.contains("legacy implicit grant"));
    assert!(
        poster.body.contains("fetch(\"/callback\""),
        "posts to its own origin only"
    );
    let policy = poster.header("content-security-policy").expect("a CSP");
    assert!(policy.contains("script-src 'sha256-"), "{policy}");
    assert!(policy.contains("connect-src 'self'"), "{policy}");
    assert!(!policy.contains("unsafe-inline"), "{policy}");
    assert_eq!(poster.header("cache-control"), Some("no-store"));
}

#[tokio::test]
async fn implicit_grant_with_wrong_state_is_rejected() {
    let auth = implicit(AUTHORIZE_URL);
    let opened = Arc::new(Mutex::new(None));
    let visits = Arc::new(Mutex::new(None));
    let result = authorize_with(
        &auth,
        &transport(),
        &runtime(),
        sequential_browser(opened, visits.clone(), |url| {
            let page = callback(url, &[]);
            let origin = page.origin().ascii_serialization();
            let fragment = format!("access_token={ACCESS_TOKEN}&state=forged");
            vec![BrowserRequest::post(page, fragment).with_header("origin", origin)]
        }),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await;
    assert_eq!(result.err(), Some(AuthorizeError::StateMismatch));
    take_visits(&visits).await;
}

#[test]
fn errors_are_log_safe_and_actionable() {
    let error = AuthorizeError::Denied {
        error: "custom_code-REDACTED-example".to_string(),
        description: Some("description-REDACTED-example".to_string()),
    };
    let logged = format!("{error:?} {error}");
    assert!(!logged.contains("REDACTED"), "{logged}");
    assert!(
        error
            .user_message()
            .contains("description-REDACTED-example")
    );
    for error in [
        AuthorizeError::TimedOut,
        AuthorizeError::StateMismatch,
        AuthorizeError::InsecureAuthorizeUrl,
    ] {
        assert!(
            error.user_message().contains("ry again") || error.user_message().contains("https")
        );
    }
}
