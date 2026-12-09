//! An OAuth 1.0 signature placed in a form body is replayed as it is by a redirect that
//! keeps the method, so such a redirect to another origin is not followed: the redirect
//! response stands. Fixture credentials are obviously fake (`.agents/rules/tests.md`).

use std::time::{Duration, SystemTime};

use api_model::{Auth, Method, OAuth1Auth, OAuth1Placement};

use crate::request_auth::apply_auth_at;
use crate::{
    AppliedAuth, Header, RequestBody, ResolvedRequest, SendSettings, TestServer, Transport,
};

use super::ReqwestTransport;

fn oauth1_in_body() -> Auth {
    Auth::OAuth1(OAuth1Auth {
        consumer_key: "token-REDACTED-consumer-key".to_string(),
        consumer_secret: "token-REDACTED-consumer-secret".to_string(),
        add_to: OAuth1Placement::Body,
        ..OAuth1Auth::default()
    })
}

#[tokio::test]
async fn test_a_body_signature_is_not_replayed_to_another_origin() {
    let target = TestServer::start().await.expect("the target server");
    let origin = TestServer::start_redirect_to(target.url())
        .await
        .expect("the redirecting server");
    let settings = SendSettings {
        follow_original_method: true,
        ..SendSettings::default()
    };
    let mut request = ResolvedRequest::new(
        Method::Post,
        origin.url().as_str(),
        vec![Header::new(
            "Content-Type",
            "application/x-www-form-urlencoded",
        )],
        RequestBody::Bytes(b"name=value".to_vec()),
        settings,
    )
    .expect("a valid URL");
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_764_590_400);
    let applied = apply_auth_at(
        &mut request,
        &oauth1_in_body(),
        &[],
        str::to_string,
        now,
        &mut Vec::new(),
    );
    assert_eq!(applied, AppliedAuth::Applied);
    assert!(request.auth_in_body, "the signature went into the body");

    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());
    let response = transport.send(request).await.expect("the send completes");

    assert_eq!(response.status, 302, "the redirect response stands");
    assert_eq!(origin.requests().len(), 1, "the first hop was sent");
    assert!(
        target.requests().is_empty(),
        "the signed body never reached the other origin"
    );
}
