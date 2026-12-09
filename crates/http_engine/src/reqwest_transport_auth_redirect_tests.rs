//! The headers an auth adds besides `Authorization` — SigV4's `X-Amz-*` and an API key's
//! header — stop at a redirect to another origin and follow a same-origin one. Fixture
//! credentials are obviously fake (`.agents/rules/tests.md`).

use std::time::{Duration, SystemTime};

use api_model::{ApiKeyLocation, Auth, AwsSigV4Auth, Method};
use url::Url;

use crate::request_auth::apply_auth_at;
use crate::test_server::ReceivedRequest;
use crate::{AppliedAuth, RequestBody, ResolvedRequest, SendSettings, TestServer, Transport};

use super::ReqwestTransport;

const API_KEY_HEADER: &str = "X-Api-Key";
const API_KEY: &str = "token-REDACTED-api-key";

fn sigv4() -> Auth {
    Auth::AwsSigV4(AwsSigV4Auth {
        access_key: "AKIDEXAMPLE".to_string(),
        secret_key: "token-REDACTED-aws-secret-key".to_string(),
        session_token: Some("token-REDACTED-session".to_string()),
        region: "us-east-1".to_string(),
        service: "s3".to_string(),
        ..AwsSigV4Auth::default()
    })
}

fn api_key() -> Auth {
    Auth::ApiKey {
        key: Some(API_KEY_HEADER.to_string()),
        value: Some(API_KEY.to_string()),
        location: Some(ApiKeyLocation::Header),
        extra: Default::default(),
    }
}

/// `auth` applied to a GET of `url`, then sent; what reached each server comes back.
async fn send_with_auth(url: &Url, auth: &Auth) -> ResolvedRequest {
    let mut request = ResolvedRequest::new(
        Method::Get,
        url.as_str(),
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a valid URL");
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_764_590_400);
    let applied = apply_auth_at(
        &mut request,
        auth,
        &[],
        str::to_string,
        now,
        &mut Vec::new(),
    );
    assert_eq!(applied, AppliedAuth::Applied);
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());
    transport
        .send(request.clone())
        .await
        .expect("the redirect is followed");
    request
}

fn has_header(received: &ReceivedRequest, name: &str) -> bool {
    received
        .headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case(name))
}

fn x_amz_headers(received: &ReceivedRequest) -> Vec<String> {
    received
        .headers
        .iter()
        .filter(|header| header.name.to_ascii_lowercase().starts_with("x-amz-"))
        .map(|header| header.name.clone())
        .collect()
}

#[tokio::test]
async fn sigv4_headers_never_reach_the_origin_a_redirect_points_to() {
    let target = TestServer::start().await.expect("the target server");
    let origin = TestServer::start_redirect_to(target.url())
        .await
        .expect("the redirecting server");

    let sent = send_with_auth(origin.url(), &sigv4()).await;

    let first = origin.requests();
    let signed = first.first().expect("the first hop arrived");
    for name in ["x-amz-date", "x-amz-content-sha256", "x-amz-security-token"] {
        assert!(
            has_header(signed, name),
            "{name} was signed onto the first hop"
        );
        assert!(
            sent.auth_header_names
                .iter()
                .any(|added| added.eq_ignore_ascii_case(name)),
            "{name} is recorded as auth-added"
        );
    }
    let hop = target.requests();
    let redirected = hop.first().expect("the redirect reached the target");
    assert_eq!(x_amz_headers(redirected), Vec::<String>::new());
    assert!(!has_header(redirected, "authorization"));
}

#[tokio::test]
async fn an_api_key_header_never_reaches_the_origin_a_redirect_points_to() {
    let target = TestServer::start().await.expect("the target server");
    let origin = TestServer::start_redirect_to(target.url())
        .await
        .expect("the redirecting server");

    send_with_auth(origin.url(), &api_key()).await;

    let first = origin.requests();
    assert!(has_header(
        first.first().expect("first hop"),
        API_KEY_HEADER
    ));
    let hop = target.requests();
    assert!(!has_header(
        hop.first().expect("the redirected hop"),
        API_KEY_HEADER
    ));
}

#[tokio::test]
async fn auth_added_headers_follow_a_same_origin_redirect() {
    let server = TestServer::start_redirects(&[302])
        .await
        .expect("the redirecting server");

    send_with_auth(server.url(), &api_key()).await;
    send_with_auth(server.url(), &sigv4()).await;

    let received = server.requests();
    assert_eq!(received.len(), 4, "two sends of two hops each");
    let api_key_hop = received.get(1).expect("the API key send's second hop");
    assert!(has_header(api_key_hop, API_KEY_HEADER));
    let sigv4_hop = received.get(3).expect("the SigV4 send's second hop");
    assert!(has_header(sigv4_hop, "x-amz-date"));
    assert!(has_header(sigv4_hop, "x-amz-security-token"));
}
