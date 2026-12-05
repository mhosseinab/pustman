//! The token request's safety edges: which token URLs are refused, redirects,
//! refresh, tolerant parsing, and the identity provider's text never echoing our
//! credentials. Fixture credentials are obviously fake (`.agents/rules/tests.md`).

use api_model::{ClientAuthentication, OAuth2Grant};
use time::Duration;

use crate::ReqwestTransport;
use crate::oauth2_grants::oauth2_test_support::{
    ACCESS_TOKEN, CLIENT_ID, CLIENT_SECRET, Idp, PASSWORD, REFRESH_TOKEN, Reply,
    client_credentials, field, fixed_now, header, password_grant, token_reply,
};
use crate::oauth2_grants::{
    MAX_ERROR_DESCRIPTION_CHARS, MAX_TOKEN_RESPONSE_BYTES, OAuthError, TokenSet,
    refresh_with_clock, request_token_with_clock,
};

fn transport() -> ReqwestTransport {
    ReqwestTransport::new(tokio::runtime::Handle::current())
}

#[tokio::test]
async fn plain_http_token_url_off_this_machine_is_refused_before_sending() {
    for url in [
        "http://idp.example.test/oauth/token",
        "http://10.0.0.1/oauth/token",
    ] {
        let auth = password_grant(url, ClientAuthentication::Body);
        let error = request_token_with_clock(&auth, &transport(), fixed_now)
            .await
            .expect_err("plain http to another host is refused");
        assert_eq!(error, OAuthError::InsecureTokenUrl, "{url}");
        assert!(error.user_message().contains("https"));
    }
}

#[tokio::test]
async fn empty_or_non_http_token_url_is_invalid() {
    for url in ["", "not a url", "ftp://127.0.0.1/token"] {
        let auth = client_credentials(url, ClientAuthentication::Header);
        let error = request_token_with_clock(&auth, &transport(), fixed_now)
            .await
            .expect_err("no usable token URL");
        assert_eq!(error, OAuthError::InvalidTokenUrl, "{url:?}");
    }
}

#[tokio::test]
async fn a_loopback_ip_token_url_over_plain_http_is_allowed() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Header);

    let tokens = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect("a loopback IP over http is allowed");
    assert_eq!(tokens.access_token, ACCESS_TOKEN);
}

/// RFC 8252 §8.3: the name `localhost` is resolved and may leave the machine; only the
/// loopback IP literal is trusted over plain http.
#[tokio::test]
async fn localhost_by_name_over_plain_http_is_refused_before_sending() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let url = idp.token_url().replace("127.0.0.1", "localhost");
    let auth = password_grant(&url, ClientAuthentication::Body);

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("plain http to the name localhost is refused");

    assert_eq!(error, OAuthError::InsecureTokenUrl);
    assert!(error.user_message().contains("127.0.0.1"));
    assert!(idp.requests().is_empty(), "nothing was sent");
}

/// Userinfo in the token URL would go on the wire as a second Basic credential.
#[tokio::test]
async fn a_token_url_carrying_userinfo_is_refused_before_sending() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    for userinfo in ["id:secret-REDACTED-example@", "id@"] {
        let url = idp
            .token_url()
            .replace("http://", &format!("http://{userinfo}"));
        let auth = client_credentials(&url, ClientAuthentication::Header);

        let error = request_token_with_clock(&auth, &transport(), fixed_now)
            .await
            .expect_err("userinfo in the token URL is refused");
        assert_eq!(error, OAuthError::InvalidTokenUrl, "{userinfo}");
    }
    assert!(idp.requests().is_empty(), "nothing was sent");
}

/// An echoed credential in `error` never survives in part: not one longer than the code
/// cap, not one holding a `"` the §5.2 charset drops.
#[tokio::test]
async fn a_credential_echoed_in_the_error_code_never_shows_even_in_part() {
    let long_secret = format!("long-secret-REDACTED-example-{}", "s".repeat(80));
    let quoted_secret = "quoted\"secret-REDACTED-example";
    for secret in [long_secret.as_str(), quoted_secret] {
        let echoed = serde_json::json!({ "error": format!("bad_{secret}") }).to_string();
        let idp = Idp::start(Reply::json(400, echoed))
            .await
            .expect("the IdP starts");
        let mut auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);
        auth.client_secret = secret.to_string();

        let error = request_token_with_clock(&auth, &transport(), fixed_now)
            .await
            .expect_err("refused");

        // Any 12-character window of the secret is a fragment that must not appear.
        let characters: Vec<char> = secret.chars().collect();
        let fragments: Vec<String> = characters
            .windows(12)
            .map(|window| window.iter().collect())
            .collect();
        for text in [
            error.user_message(),
            format!("{error:?}"),
            error.to_string(),
        ] {
            for fragment in &fragments {
                assert!(!text.contains(fragment.as_str()), "{fragment} in {text}");
            }
        }
    }
}

/// `Debug` and `Display` print only a registered §5.2 code; anything else is a length.
#[tokio::test]
async fn an_unregistered_error_code_stays_out_of_debug_and_display() {
    let idp = Idp::start(Reply::json(400, r#"{"error":"vendor_specific_code"}"#))
        .await
        .expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("refused");

    assert!(!format!("{error:?}").contains("vendor_specific_code"));
    assert!(!error.to_string().contains("vendor_specific_code"));
    assert!(error.user_message().contains("vendor_specific_code"));
}

#[tokio::test]
async fn a_redirect_from_the_token_endpoint_is_not_followed() {
    let idp = Idp::start(Reply {
        status: 307,
        content_type: "text/plain",
        body: String::new(),
        location: Some("http://127.0.0.1:9/elsewhere"),
    })
    .await
    .expect("the IdP starts");
    let auth = password_grant(&idp.token_url(), ClientAuthentication::Body);

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("a redirect is a failure");

    assert_eq!(error, OAuthError::Redirected { status: 307 });
    assert_eq!(idp.requests().len(), 1, "the credentials went to one place");
}

#[tokio::test]
async fn expires_in_as_a_string_or_float_still_sets_the_expiry() {
    for expires_in in [r#""1800""#, "1800.0"] {
        let idp = Idp::start(Reply::json(
            200,
            format!(r#"{{"access_token":"{ACCESS_TOKEN}","token_type":"bearer","expires_in":{expires_in}}}"#),
        ))
        .await
        .expect("the IdP starts");
        let auth = client_credentials(&idp.token_url(), ClientAuthentication::Header);

        let tokens = request_token_with_clock(&auth, &transport(), fixed_now)
            .await
            .expect("a token");
        assert_eq!(
            tokens.expires_at,
            Some(fixed_now() + Duration::seconds(1800)),
            "{expires_in}"
        );
        assert_eq!(tokens.token_type, "bearer");
        assert_eq!(tokens.refresh_token, None);
        assert_eq!(
            tokens.scope.as_deref(),
            Some("read write"),
            "an omitted scope is the requested one (RFC 6749 §5.1)"
        );
    }
}

#[tokio::test]
async fn refresh_runs_the_refresh_token_grant_and_keeps_the_old_refresh_token() {
    let idp = Idp::start(Reply::json(
        200,
        r#"{"access_token":"access-token-2-REDACTED-example","token_type":"Bearer","expires_in":60}"#,
    ))
    .await
    .expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);
    let tokens = TokenSet {
        access_token: ACCESS_TOKEN.to_string(),
        token_type: "Bearer".to_string(),
        expires_at: Some(fixed_now()),
        refresh_token: Some(REFRESH_TOKEN.to_string()),
        scope: Some("read".to_string()),
    };

    let renewed = refresh_with_clock(&auth, &tokens, &transport(), fixed_now)
        .await
        .expect("the token is renewed");

    assert_eq!(renewed.access_token, "access-token-2-REDACTED-example");
    assert_eq!(renewed.refresh_token.as_deref(), Some(REFRESH_TOKEN));
    assert_eq!(renewed.scope.as_deref(), Some("read"));
    assert_eq!(
        renewed.expires_at,
        Some(fixed_now() + Duration::seconds(60))
    );
    let request = idp.only_request();
    assert_eq!(
        field(&request, "grant_type").as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        field(&request, "refresh_token").as_deref(),
        Some(REFRESH_TOKEN)
    );
    assert_eq!(field(&request, "client_id").as_deref(), Some(CLIENT_ID));
    assert_eq!(
        field(&request, "client_secret").as_deref(),
        Some(CLIENT_SECRET)
    );
}

#[tokio::test]
async fn refresh_without_a_refresh_token_sends_nothing() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);
    let tokens = TokenSet {
        access_token: ACCESS_TOKEN.to_string(),
        token_type: "Bearer".to_string(),
        expires_at: None,
        refresh_token: None,
        scope: None,
    };

    let error = refresh_with_clock(&auth, &tokens, &transport(), fixed_now)
        .await
        .expect_err("nothing to refresh with");
    assert_eq!(error, OAuthError::NoRefreshToken);
    assert!(idp.requests().is_empty());
}

#[tokio::test]
async fn an_error_description_echoing_our_credentials_never_shows_them() {
    let idp = Idp::start(Reply::json(
        401,
        format!(
            r#"{{"error":"invalid_grant","error_description":"bad password {PASSWORD} for secret {CLIENT_SECRET}"}}"#
        ),
    ))
    .await
    .expect("the IdP starts");
    let auth = password_grant(&idp.token_url(), ClientAuthentication::Header);

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("refused");

    for text in [
        error.user_message(),
        format!("{error:?}"),
        error.to_string(),
    ] {
        assert!(text.contains("invalid_grant"), "{text}");
        assert!(!text.contains(PASSWORD), "{text}");
        assert!(!text.contains(CLIENT_SECRET), "{text}");
    }
    assert!(error.user_message().contains("bad password"));
}

#[tokio::test]
async fn a_too_short_to_mask_secret_drops_the_description_that_echoes_it() {
    let idp = Idp::start(Reply::json(
        400,
        r#"{"error":"invalid_client","error_description":"secret xyz is wrong"}"#,
    ))
    .await
    .expect("the IdP starts");
    let mut auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);
    auth.client_secret = "xyz".to_string();

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("refused");
    let OAuthError::Server { description, .. } = &error else {
        panic!("expected a §5.2 error, got {error:?}");
    };
    assert_eq!(*description, None);
}

#[tokio::test]
async fn a_long_error_description_is_capped_and_kept_out_of_debug_and_display() {
    let long = "x".repeat(MAX_ERROR_DESCRIPTION_CHARS * 4);
    let idp = Idp::start(Reply::json(
        400,
        format!(r#"{{"error":"invalid_scope","error_description":"{long}"}}"#),
    ))
    .await
    .expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("refused");
    let OAuthError::Server { description, .. } = &error else {
        panic!("expected a §5.2 error, got {error:?}");
    };
    let description = description.as_deref().expect("a description");
    assert_eq!(description.chars().count(), MAX_ERROR_DESCRIPTION_CHARS + 1);
    assert!(!format!("{error:?}").contains("xxxx"));
    assert!(!error.to_string().contains("xxxx"));
}

#[tokio::test]
async fn a_success_status_carrying_an_error_object_is_a_refusal() {
    let idp = Idp::start(Reply::json(
        200,
        r#"{"error":"unauthorized_client","error_description":"not allowed"}"#,
    ))
    .await
    .expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("refused");
    assert!(
        matches!(&error, OAuthError::Server { status: 200, error, .. } if error == "unauthorized_client"),
        "{error:?}"
    );
}

#[tokio::test]
async fn an_unreadable_answer_is_not_a_token() {
    let oversized = format!(
        r#"{{"access_token":"{ACCESS_TOKEN}","padding":"{}"}}"#,
        "p".repeat(MAX_TOKEN_RESPONSE_BYTES)
    );
    let cases = [
        (Reply::json(200, oversized), "too large"),
        (Reply::json(200, "<html>login</html>"), "not JSON"),
        (
            Reply::json(200, r#"{"token_type":"Bearer"}"#),
            "no access_token",
        ),
    ];
    for (reply, reason) in cases {
        let idp = Idp::start(reply).await.expect("the IdP starts");
        let auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);
        let error = request_token_with_clock(&auth, &transport(), fixed_now)
            .await
            .expect_err("no token");
        assert!(
            matches!(error, OAuthError::InvalidResponse { .. }),
            "{error:?}"
        );
        assert!(
            error.user_message().contains(reason),
            "{}",
            error.user_message()
        );
    }
}

#[tokio::test]
async fn a_server_failure_without_an_oauth_error_reports_its_status() {
    let idp = Idp::start(Reply {
        status: 503,
        content_type: "text/html",
        body: "<html>down</html>".to_string(),
        location: None,
    })
    .await
    .expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("no token");
    assert_eq!(error, OAuthError::UnexpectedStatus { status: 503 });
}

#[tokio::test]
async fn browser_grants_are_not_requested_here() {
    let mut auth = client_credentials("https://idp.example.test/token", ClientAuthentication::Body);
    auth.grant = OAuth2Grant::Implicit {
        auth_url: "https://idp.example.test/authorize".to_string(),
    };
    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("not this way");
    assert!(matches!(error, OAuthError::UnsupportedGrant { .. }));
}

#[tokio::test]
async fn header_mode_with_an_empty_client_id_sends_no_client_authentication() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let mut auth = password_grant(&idp.token_url(), ClientAuthentication::Header);
    auth.client_id = String::new();
    auth.client_secret = String::new();

    request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect("a token");
    let request = idp.only_request();
    assert_eq!(header(&request, "authorization"), None);
    assert_eq!(field(&request, "client_id"), None);
}
