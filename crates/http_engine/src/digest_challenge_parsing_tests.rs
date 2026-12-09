//! Digest challenges as servers actually send them: several challenges folded into one
//! `WWW-Authenticate` field, and challenge parameters carrying line breaks that must
//! never reach the `Authorization` header.

use api_model::{DigestAlgorithm, Method};

use super::digest_test_support::{
    RFC_CNONCE, RFC_MD5_CHALLENGE, RFC_PASSWORD, RFC_SHA256_CHALLENGE, RFC_URI, RFC_USERNAME,
    parameter,
};
use super::{DigestCredentials, answer_with};
use crate::request::Header;

fn answer_to(headers: &[Header], algorithm: DigestAlgorithm) -> Option<String> {
    let credentials = DigestCredentials::new(
        RFC_USERNAME.to_string(),
        RFC_PASSWORD.to_string(),
        algorithm,
    );
    answer_with(
        headers,
        &credentials,
        &Method::Get,
        RFC_URI,
        |client, params| client.respond_with_testing_cnonce(params, RFC_CNONCE),
    )
    .ok()
    .map(|answer| answer.authorization)
}

#[test]
fn sha_256_is_found_after_md5_in_one_folded_header() {
    let folded = format!("{RFC_MD5_CHALLENGE}, {RFC_SHA256_CHALLENGE}");
    let headers = [Header::new("WWW-Authenticate", folded)];

    let authorization =
        answer_to(&headers, DigestAlgorithm::Sha256).expect("the SHA-256 challenge is answered");

    assert_eq!(
        parameter(&authorization, "algorithm").as_deref(),
        Some("SHA-256")
    );
}

#[test]
fn md5_is_answered_from_the_front_of_a_folded_header() {
    let folded = format!("{RFC_MD5_CHALLENGE}, {RFC_SHA256_CHALLENGE}");
    let headers = [Header::new("WWW-Authenticate", folded)];

    let authorization =
        answer_to(&headers, DigestAlgorithm::Md5).expect("the MD5 challenge is answered");

    assert_eq!(
        parameter(&authorization, "algorithm").as_deref(),
        Some("MD5")
    );
}

#[test]
fn a_line_break_in_the_nonce_or_opaque_never_reaches_the_authorization_header() {
    for challenge in [
        r#"Digest realm="example", qop="auth", algorithm=MD5, nonce="abc\r\nX-Injected: 1", opaque="o""#,
        r#"Digest realm="example", qop="auth", algorithm=MD5, nonce="abc", opaque="o\r\nX-Injected: 1""#,
        "Digest realm=\"example\", qop=\"auth\", algorithm=MD5, nonce=\"abc\r\nX-Injected: 1\", opaque=\"o\"",
    ] {
        let headers = [Header::new("WWW-Authenticate", challenge)];

        if let Some(authorization) = answer_to(&headers, DigestAlgorithm::Md5) {
            assert!(
                !authorization.contains('\r') && !authorization.contains('\n'),
                "a line break was copied into the Authorization header"
            );
        }
    }
}
