//! The client-credentials and password grants against a loopback token endpoint (
//! RFC 6749 §4.3, §4.4, §5): what goes on the wire through our own transport, and what
//! comes back. Fixture credentials are obviously fake (`.agents/rules/tests.md`).

use api_model::ClientAuthentication;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use time::Duration;

use super::oauth2_test_support::{
    ACCESS_TOKEN, CLIENT_ID, CLIENT_SECRET, Idp, PASSWORD, REFRESH_TOKEN, Reply, USERNAME,
    client_credentials, field, fixed_now, header, password_grant, token_reply,
};
use super::{OAuthError, request_token_with_clock};
use crate::ReqwestTransport;

fn transport() -> ReqwestTransport {
    ReqwestTransport::new(tokio::runtime::Handle::current())
}

#[tokio::test]
async fn client_credentials_returns_token_set() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Body);

    let tokens = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect("the token endpoint grants a token");

    assert_eq!(tokens.access_token, ACCESS_TOKEN);
    assert_eq!(tokens.token_type, "Bearer");
    assert_eq!(
        tokens.expires_at,
        Some(fixed_now() + Duration::seconds(3600))
    );
    assert_eq!(tokens.refresh_token.as_deref(), Some(REFRESH_TOKEN));
    assert_eq!(tokens.scope.as_deref(), Some("read write"));

    let request = idp.only_request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path_and_query, "/oauth/token");
    assert_eq!(
        header(&request, "content-type").as_deref(),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        field(&request, "grant_type").as_deref(),
        Some("client_credentials")
    );
    assert_eq!(field(&request, "scope").as_deref(), Some("read write"));

    let debug = format!("{tokens:?}");
    assert!(!debug.contains(ACCESS_TOKEN), "{debug}");
    assert!(!debug.contains(REFRESH_TOKEN), "{debug}");
}

#[tokio::test]
async fn password_grant_sends_credentials_in_body() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let auth = password_grant(&idp.token_url(), ClientAuthentication::Body);

    request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect("the token endpoint grants a token");

    let request = idp.only_request();
    assert_eq!(field(&request, "grant_type").as_deref(), Some("password"));
    assert_eq!(field(&request, "username").as_deref(), Some(USERNAME));
    assert_eq!(field(&request, "password").as_deref(), Some(PASSWORD));
    assert_eq!(field(&request, "client_id").as_deref(), Some(CLIENT_ID));
    assert_eq!(
        field(&request, "client_secret").as_deref(),
        Some(CLIENT_SECRET)
    );
    assert_eq!(
        header(&request, "authorization"),
        None,
        "body mode sends no Basic header (RFC 6749 §2.3.1: one method only)"
    );
    assert!(
        !request.path_and_query.contains(PASSWORD),
        "credentials never go in the URL"
    );
}

#[tokio::test]
async fn client_auth_header_mode_uses_basic() {
    let idp = Idp::start(token_reply()).await.expect("the IdP starts");
    let mut auth = client_credentials(&idp.token_url(), ClientAuthentication::Header);
    // RFC 6749 §2.3.1: both halves are form-urlencoded before the Base64 step.
    auth.client_id = "client id:example".to_string();
    auth.client_secret = "secret/REDACTED+example".to_string();

    request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect("the token endpoint grants a token");

    let request = idp.only_request();
    let expected = format!(
        "Basic {}",
        STANDARD.encode("client+id%3Aexample:secret%2FREDACTED%2Bexample")
    );
    assert_eq!(
        header(&request, "authorization").as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(field(&request, "client_id"), None);
    assert_eq!(field(&request, "client_secret"), None);
}

#[tokio::test]
async fn error_response_maps_rfc6749_error() {
    let idp = Idp::start(Reply::json(
        400,
        r#"{"error":"invalid_client","error_description":"Client authentication failed","error_uri":"https://idp.example.test/errors/invalid_client"}"#,
    ))
    .await
    .expect("the IdP starts");
    let auth = client_credentials(&idp.token_url(), ClientAuthentication::Header);

    let error = request_token_with_clock(&auth, &transport(), fixed_now)
        .await
        .expect_err("the token endpoint refuses");

    match &error {
        OAuthError::Server {
            status,
            error,
            description,
        } => {
            assert_eq!(*status, 400);
            assert_eq!(error, "invalid_client");
            assert_eq!(description.as_deref(), Some("Client authentication failed"));
        }
        other => panic!("expected the §5.2 error, got {other:?}"),
    }
    let message = error.user_message();
    assert!(message.contains("invalid_client"), "{message}");
    assert!(
        message.contains("Client authentication failed"),
        "{message}"
    );
}
