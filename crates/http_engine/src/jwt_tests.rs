use api_model::JwtAlgorithm;
use jsonwebtoken::{Algorithm, DecodingKey, decode, decode_header};
use serde_json::{Value, json};

use super::{JwtError, sign};
use crate::jwt_signing_tests::{TEST_ONLY_HMAC_SECRET, jwt_auth, rsa_key_pair, signature_only};

#[test]
fn hs256_token_verifies_with_same_secret() {
    let auth = jwt_auth(
        JwtAlgorithm::Hs256,
        TEST_ONLY_HMAC_SECRET,
        r#"{"sub":"user-42","name":"Test User"}"#,
    );

    let token = sign(&auth).expect("HS256 signs");

    let header = decode_header(&token).expect("header decodes");
    assert_eq!(header.alg, Algorithm::HS256);
    assert_eq!(header.typ.as_deref(), Some("JWT"));
    let verified = decode::<Value>(
        &token,
        &DecodingKey::from_secret(TEST_ONLY_HMAC_SECRET.as_bytes()).expect("secret"),
        &signature_only(Algorithm::HS256),
    )
    .expect("the token verifies with the same secret");
    // Exactly the payload: no `iat` or `exp` the payload did not ask for.
    assert_eq!(
        verified.claims,
        json!({"sub": "user-42", "name": "Test User"})
    );

    let wrong = decode::<Value>(
        &token,
        &DecodingKey::from_secret(b"another-test-only-secret").expect("secret"),
        &signature_only(Algorithm::HS256),
    );
    assert!(wrong.is_err(), "a different secret must not verify");
}

#[test]
fn rs256_token_verifies_with_public_key() {
    let keys = rsa_key_pair();
    let auth = jwt_auth(
        JwtAlgorithm::Rs256,
        &keys.private_pem,
        r#"{"iss":"pustman-tests","exp":4102444800}"#,
    );

    let token = sign(&auth).expect("RS256 signs");

    let header = decode_header(&token).expect("header decodes");
    assert_eq!(header.alg, Algorithm::RS256);
    assert_eq!(header.typ.as_deref(), Some("JWT"));
    let public_key =
        DecodingKey::from_rsa_pem(keys.public_pem.as_bytes()).expect("public key parses");
    let verified = decode::<Value>(&token, &public_key, &signature_only(Algorithm::RS256))
        .expect("the token verifies with the public key");
    assert_eq!(
        verified.claims,
        json!({"iss": "pustman-tests", "exp": 4102444800_u64})
    );
}

#[test]
fn invalid_payload_json_names_the_problem() {
    let auth = jwt_auth(
        JwtAlgorithm::Hs256,
        TEST_ONLY_HMAC_SECRET,
        "{\n  \"sub\": \"user-42\",\n  \"role\": \n}",
    );

    let error = sign(&auth).expect_err("a payload that is not JSON cannot be signed");

    assert_eq!(error, JwtError::InvalidPayload { line: 4, column: 1 });
    let message = error.to_string();
    assert!(message.contains("payload"), "{message}");
    assert!(message.contains("line 4, column 1"), "{message}");
    for leaked in [TEST_ONLY_HMAC_SECRET, "user-42", "role"] {
        assert!(!message.contains(leaked), "{message} leaks {leaked}");
        assert!(
            !format!("{error:?}").contains(leaked),
            "Debug leaks {leaked}"
        );
    }
}
