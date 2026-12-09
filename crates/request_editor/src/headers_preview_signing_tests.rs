//! The auto-header preview, recomputed on every draft change, lists the body-mode
//! headers of a SigV4- or JWT-signed request exactly as for an unsigned one: it does
//! not sign on the foreground to find them.

use std::collections::BTreeMap;

use api_model::{Auth, AwsSigV4Auth, Body, Method, RawLanguage};

use super::auto_headers_for;

fn preview(auth: Auth) -> Vec<(String, String)> {
    let mut request = crate::new_request::fresh_request();
    request.method = Method::Post;
    request.url = "https://example.test/items".to_string();
    request.body = Body::Raw {
        language: RawLanguage::Json,
        text: "{\"name\":\"value\"}".to_string(),
        extra: BTreeMap::new(),
    };
    request.auth = auth;
    auto_headers_for(&request)
        .into_iter()
        .map(|header| (header.name, header.value))
        .collect()
}

#[test]
fn test_a_sigv4_request_previews_the_same_body_headers_as_an_unsigned_one() {
    let signed = preview(Auth::AwsSigV4(AwsSigV4Auth {
        access_key: "AKIDEXAMPLE".to_string(),
        secret_key: "token-REDACTED-aws-secret-key".to_string(),
        region: "us-east-1".to_string(),
        service: "execute-api".to_string(),
        ..AwsSigV4Auth::default()
    }));

    assert!(!signed.is_empty(), "the body's headers are listed");
    assert_eq!(signed, preview(Auth::None));
}
