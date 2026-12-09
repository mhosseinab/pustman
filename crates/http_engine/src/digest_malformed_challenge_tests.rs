//! A Digest challenge without a nonce is reported as malformed, not as a server that
//! does not offer the chosen algorithm.

use api_model::{DigestAlgorithm, Method};

use super::{DigestCredentials, DigestRefusal, answer};
use crate::request::Header;

#[test]
fn test_a_challenge_without_a_nonce_is_reported_as_malformed() {
    let credentials = DigestCredentials::new(
        "Mufasa".to_string(),
        "pw-REDACTED-example".to_string(),
        DigestAlgorithm::Md5,
    );
    let headers = [Header::new(
        "WWW-Authenticate",
        r#"Digest realm="example.test", qop="auth""#,
    )];

    let refusal = answer(&headers, &credentials, &Method::Get, "/dir/index.html")
        .expect_err("nothing to answer");

    assert_eq!(refusal, DigestRefusal::MalformedChallenge);
    assert!(refusal.kind().contains("malformed"));
}
