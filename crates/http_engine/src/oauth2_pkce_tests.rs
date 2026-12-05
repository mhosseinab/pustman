//! The authorization-code grant with PKCE (RFC 7636, RFC 8252 §7.3): the S256
//! challenge, the loopback callback and its `state` check, and the code exchange.
//! Fixture credentials are obviously fake (`.agents/rules/tests.md`).

use std::net::{IpAddr, Ipv4Addr};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use super::oauth2_pkce_test_support::{
    BrowserRequest, CODE, FakeBrowser, authorization_code, callback, query,
};
use super::{
    AuthorizeError, AuthorizeOptions, CallbackListener, OAuthState, Pkce, ResponseKind,
    authorize_with, challenge_for,
};
use crate::ReqwestTransport;
use crate::oauth2_grants::oauth2_test_support::{ACCESS_TOKEN, Idp, field, fixed_now, token_reply};

fn transport() -> ReqwestTransport {
    ReqwestTransport::new(tokio::runtime::Handle::current())
}

#[test]
fn challenge_is_s256_of_verifier() {
    // RFC 7636 Appendix B.
    assert_eq!(
        challenge_for("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );

    let pkce = Pkce::generate();
    let verifier = pkce.verifier();
    assert!(
        (43..=128).contains(&verifier.len()),
        "RFC 7636 §4.1 length, got {}",
        verifier.len()
    );
    assert!(
        verifier
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-._~".contains(character)),
        "only unreserved characters"
    );
    assert_eq!(
        pkce.challenge(),
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
    );
    assert_ne!(
        Pkce::generate().verifier(),
        verifier,
        "every flow gets its own verifier"
    );
    assert!(
        !format!("{pkce:?}").contains(verifier),
        "Debug masks the verifier"
    );
}

#[tokio::test]
async fn callback_with_wrong_state_rejected() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = authorization_code("https://idp.example.test/authorize", &idp.token_url());
    let browser = FakeBrowser::default();

    let result = authorize_with(
        &auth,
        &transport(),
        &tokio::runtime::Handle::current(),
        browser.opener(|url| {
            BrowserRequest::get(callback(
                url,
                &[("code", CODE), ("state", "state-forged-by-an-attacker")],
            ))
        }),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await;

    assert!(
        matches!(result, Err(AuthorizeError::StateMismatch)),
        "{result:?}"
    );
    assert!(idp.requests().is_empty(), "the code is never exchanged");
    let visits = browser.visits().await;
    assert_eq!(visits.len(), 1);
    assert_eq!(visits[0].status, 400, "the browser is told it failed");
    assert!(!visits[0].body.contains(CODE), "the page reflects nothing");
}

#[tokio::test]
async fn code_exchanged_with_verifier() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = authorization_code("https://idp.example.test/authorize", &idp.token_url());
    let browser = FakeBrowser::default();

    let tokens = authorize_with(
        &auth,
        &transport(),
        &tokio::runtime::Handle::current(),
        browser.opener(|url| {
            let state = query(url, "state").unwrap_or_default();
            BrowserRequest::get(callback(url, &[("code", CODE), ("state", &state)]))
        }),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await
    .expect("the code is exchanged for a token");
    assert_eq!(tokens.access_token, ACCESS_TOKEN);

    let authorize_url = browser.only_opened();
    assert_eq!(
        query(&authorize_url, "response_type").as_deref(),
        Some("code")
    );
    assert_eq!(
        query(&authorize_url, "code_challenge_method").as_deref(),
        Some("S256")
    );
    let challenge = query(&authorize_url, "code_challenge").expect("a code challenge");

    let request = idp.only_request();
    assert_eq!(
        field(&request, "grant_type").as_deref(),
        Some("authorization_code")
    );
    assert_eq!(field(&request, "code").as_deref(), Some(CODE));
    assert_eq!(
        field(&request, "redirect_uri"),
        query(&authorize_url, "redirect_uri"),
        "the same redirect_uri as the authorize request (RFC 6749 §4.1.3)"
    );
    let verifier = field(&request, "code_verifier").expect("the verifier is sent");
    assert_eq!(challenge_for(&verifier), challenge);

    let visits = browser.visits().await;
    assert_eq!(visits.len(), 1);
    assert_eq!(visits[0].status, 200);
    assert!(visits[0].body.contains("You can close this tab"));
}

#[tokio::test]
async fn listener_binds_loopback_only() {
    let listener = CallbackListener::bind(
        &tokio::runtime::Handle::current(),
        OAuthState::generate(),
        ResponseKind::Code,
        &AuthorizeOptions::default(),
    )
    .await
    .expect("the listener binds");

    let address = listener.local_addr();
    assert_eq!(address.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_ne!(address.port(), 0, "an OS-assigned port");
    let redirect_uri = listener.redirect_uri();
    assert_eq!(
        redirect_uri.as_str(),
        format!("http://127.0.0.1:{}/callback", address.port()),
        "an IP literal, not the name localhost (RFC 8252 §7.3, §8.3)"
    );

    // The authorize URL carries that same loopback redirect.
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = authorization_code("https://idp.example.test/authorize", &idp.token_url());
    let browser = FakeBrowser::default();
    let result = authorize_with(
        &auth,
        &transport(),
        &tokio::runtime::Handle::current(),
        browser.opener(|url| BrowserRequest::get(callback(url, &[("error", "access_denied")]))),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await;
    assert!(result.is_err(), "{result:?}");
    let opened_redirect = query(&browser.only_opened(), "redirect_uri").expect("a redirect_uri");
    let opened_redirect = url::Url::parse(&opened_redirect).expect("a URL");
    assert_eq!(
        opened_redirect.host(),
        Some(url::Host::Ipv4(Ipv4Addr::LOCALHOST))
    );
    assert_eq!(opened_redirect.path(), "/callback");
    browser.visits().await;
}
