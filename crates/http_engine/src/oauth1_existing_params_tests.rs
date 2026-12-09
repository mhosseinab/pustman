//! A request that already carries `oauth_*` parameters is not signed: they would be
//! signed as ordinary parameters and then sent twice.

use api_model::{Method, OAuth1Auth, OAuth1Placement};

use super::{Freshness, OAuth1Error, sign};
use crate::request::{Header, RequestBody, ResolvedRequest, SendSettings};

fn auth() -> OAuth1Auth {
    OAuth1Auth {
        consumer_key: "token-REDACTED-consumer-key".to_string(),
        consumer_secret: "token-REDACTED-consumer-secret".to_string(),
        add_to: OAuth1Placement::Query,
        ..OAuth1Auth::default()
    }
}

fn freshness() -> Freshness {
    Freshness {
        nonce: "nonce-example".to_string(),
        timestamp: "137131201".to_string(),
    }
}

#[test]
fn test_an_oauth_parameter_already_in_the_query_refuses_the_signature() {
    let mut request = ResolvedRequest::new(
        Method::Get,
        "https://example.test/photos?oauth_token=stale&size=large",
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a valid URL");
    let before = request.url.clone();

    let result = sign(&auth(), &mut request, &freshness());

    assert_eq!(result.err(), Some(OAuth1Error::ExistingOAuthParams));
    assert_eq!(request.url, before, "the request is left untouched");
}

#[test]
fn test_an_oauth_parameter_already_in_the_form_body_refuses_the_signature() {
    let mut request = ResolvedRequest::new(
        Method::Post,
        "https://example.test/photos",
        vec![Header::new(
            "Content-Type",
            "application/x-www-form-urlencoded",
        )],
        RequestBody::Bytes(b"oauth_nonce=replayed&size=large".to_vec()),
        SendSettings::default(),
    )
    .expect("a valid URL");

    let result = sign(&auth(), &mut request, &freshness());

    assert_eq!(result.err(), Some(OAuth1Error::ExistingOAuthParams));
}
