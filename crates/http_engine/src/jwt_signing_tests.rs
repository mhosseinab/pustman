//! The JWT signer beyond the three Verify tests: the other algorithms, the
//! base64-secret flag, the custom header, and every key error. Wired at the crate root so
//! the `jwt::` Verify filter keeps its count. Also holds the fixtures `jwt_tests.rs` uses.
//!
//! Every key is generated when the tests run; none is checked in. RSA generation needs
//! rcgen's `aws_lc_rs` backend (this crate's dev-dependency turns it on): its default
//! `ring` backend cannot generate RSA keys.

use std::fmt::Debug;
use std::sync::OnceLock;

use api_model::{ApiKeyLocation, JwtAlgorithm, JwtBearerAuth};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jsonwebtoken::{Algorithm, DecodingKey, decode, decode_header};
use serde_json::{Value, json};

use crate::jwt::{JwtError, KeyKind, sign};

/// An HMAC secret that is obviously not a real one.
pub(crate) const TEST_ONLY_HMAC_SECRET: &str = "test-only-hmac-secret-REDACTED-example";

const PAYLOAD: &str = r#"{"sub":"user-42"}"#;

/// A generated key pair as PEM, plus the private key's PKCS#8 DER.
pub(crate) struct TestKeyPair {
    pub private_pem: String,
    pub public_pem: String,
    pub private_der: Vec<u8>,
}

fn generate(algorithm: &'static rcgen::SignatureAlgorithm) -> TestKeyPair {
    let key_pair = rcgen::KeyPair::generate_for(algorithm).expect("test key generates");
    TestKeyPair {
        private_pem: key_pair.serialize_pem(),
        public_pem: key_pair.public_key_pem(),
        private_der: key_pair.serialize_der(),
    }
}

/// A 2048-bit RSA pair, generated once per test binary: RSA generation is slow.
pub(crate) fn rsa_key_pair() -> &'static TestKeyPair {
    static RSA: OnceLock<TestKeyPair> = OnceLock::new();
    RSA.get_or_init(|| generate(&rcgen::PKCS_RSA_SHA256))
}

/// A fresh EC key pair on `curve`'s curve: (PKCS#8 private PEM, public PEM).
fn ec_key_pair(curve: &'static rcgen::SignatureAlgorithm) -> (String, String) {
    let keys = generate(curve);
    (keys.private_pem, keys.public_pem)
}

/// The RSA key of PKCS#8 `der` re-wrapped as PKCS#1 (`BEGIN RSA PRIVATE KEY`).
///
/// An RSA PKCS#8 `PrivateKeyInfo` is `SEQUENCE { INTEGER 0, AlgorithmIdentifier,
/// OCTET STRING { RSAPrivateKey } }`, and that inner `RSAPrivateKey` is the PKCS#1 key.
/// For a 2048-bit key every length past the version is in the two-byte long form, so the
/// layout is fixed; the asserts make any other shape fail loudly instead of mis-slicing.
fn pkcs1_pem(der: &[u8]) -> String {
    const RSA_ALGORITHM_IDENTIFIER: [u8; 15] = [
        0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
    ];
    assert_eq!(der.get(..2), Some(&[0x30, 0x82][..]), "outer SEQUENCE");
    assert_eq!(der.get(4..7), Some(&[0x02, 0x01, 0x00][..]), "version 0");
    assert_eq!(
        der.get(7..22),
        Some(&RSA_ALGORITHM_IDENTIFIER[..]),
        "rsaEncryption"
    );
    assert_eq!(der.get(22..24), Some(&[0x04, 0x82][..]), "OCTET STRING");
    let length = usize::from(der[24]) << 8 | usize::from(der[25]);
    let pkcs1 = der.get(26..26 + length).expect("the OCTET STRING fits");

    let body = STANDARD.encode(pkcs1);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|line| std::str::from_utf8(line).expect("base64 is ASCII"))
        .collect();
    format!(
        "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----\n",
        lines.join("\n")
    )
}

/// A JWT Bearer auth with `algorithm`, `secret_or_key` and `payload`; the rest default.
pub(crate) fn jwt_auth(
    algorithm: JwtAlgorithm,
    secret_or_key: &str,
    payload: &str,
) -> JwtBearerAuth {
    JwtBearerAuth {
        algorithm,
        secret_or_key: secret_or_key.to_owned(),
        payload: payload.to_owned(),
        header_prefix: "Bearer".to_owned(),
        add_to: ApiKeyLocation::Header,
        extra: Default::default(),
    }
}

/// A `Validation` that checks the signature and `alg` only: the signer adds no `exp`, so
/// the default required-`exp` check would reject every token these tests make.
pub(crate) fn signature_only(algorithm: Algorithm) -> jsonwebtoken::Validation {
    let mut validation = jsonwebtoken::Validation::new(algorithm);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    validation.validate_aud = false;
    validation
}

/// Neither the error's message nor its `Debug` holds any of `secrets`.
fn assert_no_leak(error: &(impl std::fmt::Display + Debug), secrets: &[&str]) {
    let message = error.to_string();
    let debug = format!("{error:?}");
    for secret in secrets {
        // A PEM's first line is a public label; its body is the secret.
        for line in secret.lines().filter(|line| !line.starts_with("-----")) {
            if line.trim().is_empty() {
                continue;
            }
            assert!(
                !message.contains(line),
                "message leaks key material: {message}"
            );
            assert!(!debug.contains(line), "Debug leaks key material: {debug}");
        }
    }
}

fn verified_claims(token: &str, key: &DecodingKey, algorithm: Algorithm) -> Value {
    decode::<Value>(token, key, &signature_only(algorithm))
        .expect("the token verifies")
        .claims
}

#[test]
fn every_hmac_and_rsa_algorithm_signs_with_its_own_alg() {
    let hmac = DecodingKey::from_secret(TEST_ONLY_HMAC_SECRET.as_bytes()).expect("secret");
    let rsa = DecodingKey::from_rsa_pem(rsa_key_pair().public_pem.as_bytes()).expect("parses");
    let cases = [
        (
            JwtAlgorithm::Hs384,
            Algorithm::HS384,
            TEST_ONLY_HMAC_SECRET,
            &hmac,
        ),
        (
            JwtAlgorithm::Hs512,
            Algorithm::HS512,
            TEST_ONLY_HMAC_SECRET,
            &hmac,
        ),
        (
            JwtAlgorithm::Rs384,
            Algorithm::RS384,
            rsa_key_pair().private_pem.as_str(),
            &rsa,
        ),
        (
            JwtAlgorithm::Rs512,
            Algorithm::RS512,
            rsa_key_pair().private_pem.as_str(),
            &rsa,
        ),
    ];
    for (algorithm, expected, key, decoding_key) in cases {
        let token = sign(&jwt_auth(algorithm, key, PAYLOAD)).expect("signs");
        assert_eq!(decode_header(&token).expect("header").alg, expected);
        assert_eq!(
            verified_claims(&token, decoding_key, expected),
            json!({"sub": "user-42"})
        );
    }
}

#[test]
fn es256_and_es384_tokens_verify_with_the_public_key() {
    let cases = [
        (
            JwtAlgorithm::Es256,
            Algorithm::ES256,
            &rcgen::PKCS_ECDSA_P256_SHA256,
        ),
        (
            JwtAlgorithm::Es384,
            Algorithm::ES384,
            &rcgen::PKCS_ECDSA_P384_SHA384,
        ),
    ];
    for (algorithm, expected, curve) in cases {
        let (private_key, public_key) = ec_key_pair(curve);
        let token = sign(&jwt_auth(algorithm, &private_key, PAYLOAD)).expect("signs");
        let decoding_key = DecodingKey::from_ec_pem(public_key.as_bytes()).expect("parses");
        assert_eq!(
            verified_claims(&token, &decoding_key, expected),
            json!({"sub": "user-42"})
        );
    }
}

#[test]
fn a_pem_key_with_surrounding_whitespace_still_signs() {
    let padded = format!("\n  {}\n\n", rsa_key_pair().private_pem);
    assert!(sign(&jwt_auth(JwtAlgorithm::Rs256, &padded, PAYLOAD)).is_ok());
}

#[test]
fn claims_keep_their_order_and_no_time_claims_are_added() {
    let payload = r#"{"z":1,"a":2,"m":{"nested":true}}"#;
    let token = sign(&jwt_auth(
        JwtAlgorithm::Hs256,
        TEST_ONLY_HMAC_SECRET,
        payload,
    ))
    .expect("signs");
    let claims_part = token.split('.').nth(1).expect("three parts");
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(claims_part)
        .expect("base64url");
    assert_eq!(claims, payload.as_bytes());
}

#[test]
fn a_secret_marked_base64_is_decoded_before_signing() {
    let raw = b"test-only\x00\xffraw-bytes";
    let encoded = STANDARD.encode(raw);
    for flag in [json!(true), json!("true")] {
        let mut auth = jwt_auth(JwtAlgorithm::Hs256, &encoded, PAYLOAD);
        auth.extra.insert("isSecretBase64Encoded".to_owned(), flag);
        let token = sign(&auth).expect("signs");
        verified_claims(
            &token,
            &DecodingKey::from_secret(raw).expect("secret"),
            Algorithm::HS256,
        );
    }

    let mut auth = jwt_auth(JwtAlgorithm::Hs256, &encoded, PAYLOAD);
    auth.extra
        .insert("isSecretBase64Encoded".to_owned(), json!(false));
    let token = sign(&auth).expect("signs");
    verified_claims(
        &token,
        &DecodingKey::from_secret(encoded.as_bytes()).expect("secret"),
        Algorithm::HS256,
    );
}

#[test]
fn a_secret_marked_base64_that_is_not_base64_is_an_error() {
    let secret = "test-only not base64 !!";
    let mut auth = jwt_auth(JwtAlgorithm::Hs256, secret, PAYLOAD);
    auth.extra
        .insert("isSecretBase64Encoded".to_owned(), json!(true));

    let error = sign(&auth).expect_err("not base64");

    assert_eq!(error, JwtError::InvalidBase64Secret);
    assert_no_leak(&error, &[secret]);
}

#[test]
fn an_empty_secret_or_key_is_an_error() {
    assert_eq!(
        sign(&jwt_auth(JwtAlgorithm::Hs256, "", PAYLOAD)),
        Err(JwtError::EmptySecret)
    );
    assert_eq!(
        sign(&jwt_auth(JwtAlgorithm::Rs256, "  \n", PAYLOAD)),
        Err(JwtError::EmptyKey {
            algorithm: JwtAlgorithm::Rs256
        })
    );
}

#[test]
fn a_payload_that_is_empty_or_not_an_object_is_an_error() {
    assert_eq!(
        sign(&jwt_auth(
            JwtAlgorithm::Hs256,
            TEST_ONLY_HMAC_SECRET,
            " \n "
        )),
        Err(JwtError::EmptyPayload)
    );
    for (payload, found) in [
        (r#"["user-42"]"#, "an array"),
        (r#""user-42""#, "a string"),
        ("42", "a number"),
        ("true", "true or false"),
        ("null", "null"),
    ] {
        let error = sign(&jwt_auth(
            JwtAlgorithm::Hs256,
            TEST_ONLY_HMAC_SECRET,
            payload,
        ))
        .expect_err("not an object");
        assert_eq!(error, JwtError::PayloadNotObject { found });
        assert!(!error.to_string().contains("user-42"));
    }
}

#[test]
fn a_key_of_the_wrong_type_names_the_key_and_the_algorithm() {
    let (ec_private_key, _) = ec_key_pair(&rcgen::PKCS_ECDSA_P256_SHA256);

    let error = sign(&jwt_auth(JwtAlgorithm::Rs256, &ec_private_key, PAYLOAD))
        .expect_err("an EC key cannot sign RS256");
    assert_eq!(
        error,
        JwtError::WrongKeyType {
            algorithm: JwtAlgorithm::Rs256,
            found: KeyKind::Ec,
        }
    );
    let message = error.to_string();
    assert!(
        message.contains("EC") && message.contains("RS256"),
        "{message}"
    );
    assert_no_leak(&error, &[&ec_private_key]);

    let error = sign(&jwt_auth(
        JwtAlgorithm::Es256,
        rsa_key_pair().private_pem.as_str(),
        PAYLOAD,
    ))
    .expect_err("an RSA key cannot sign ES256");
    assert_eq!(
        error,
        JwtError::WrongKeyType {
            algorithm: JwtAlgorithm::Es256,
            found: KeyKind::Rsa,
        }
    );
    assert_no_leak(&error, &[rsa_key_pair().private_pem.as_str()]);
}

#[test]
fn an_ec_key_on_the_wrong_curve_is_rejected() {
    let (p384_key, _) = ec_key_pair(&rcgen::PKCS_ECDSA_P384_SHA384);

    let error = sign(&jwt_auth(JwtAlgorithm::Es256, &p384_key, PAYLOAD))
        .expect_err("ES256 needs a P-256 key");

    assert_eq!(
        error,
        JwtError::KeyRejected {
            algorithm: JwtAlgorithm::Es256
        }
    );
    assert!(error.to_string().contains("P-256"), "{error}");
    assert_no_leak(&error, &[&p384_key]);
}

#[test]
fn a_public_key_or_certificate_is_named_as_such() {
    let (_, ec_public_key) = ec_key_pair(&rcgen::PKCS_ECDSA_P256_SHA256);
    for (algorithm, key) in [
        (JwtAlgorithm::Rs256, rsa_key_pair().public_pem.as_str()),
        (JwtAlgorithm::Es256, ec_public_key.as_str()),
    ] {
        let error = sign(&jwt_auth(algorithm, key, PAYLOAD)).expect_err("a public key");
        assert_eq!(error, JwtError::PublicKey { algorithm });
    }
}

#[test]
fn a_malformed_pem_is_an_error_that_does_not_echo_it() {
    let truncated: String = rsa_key_pair()
        .private_pem
        .as_str()
        .lines()
        .take(5)
        .collect::<Vec<_>>()
        .join("\n");
    for key in [
        "test-only-not-a-pem-REDACTED",
        truncated.as_str(),
        TEST_ONLY_HMAC_SECRET,
    ] {
        let error = sign(&jwt_auth(JwtAlgorithm::Rs256, key, PAYLOAD)).expect_err("malformed");
        assert_eq!(
            error,
            JwtError::MalformedKey {
                algorithm: JwtAlgorithm::Rs256
            }
        );
        assert_no_leak(&error, &[key]);
    }
}

#[test]
fn a_custom_header_adds_fields_and_may_set_typ() {
    for header in [
        json!(r#"{"kid":"test-key-1","typ":"at+jwt","alg":"HS256"}"#),
        json!({"kid": "test-key-1", "typ": "at+jwt", "alg": "HS256"}),
    ] {
        let mut auth = jwt_auth(JwtAlgorithm::Hs256, TEST_ONLY_HMAC_SECRET, PAYLOAD);
        auth.extra.insert("header".to_owned(), header);

        let token = sign(&auth).expect("signs");

        let decoded = decode_header(&token).expect("header");
        assert_eq!(decoded.alg, Algorithm::HS256);
        assert_eq!(decoded.kid.as_deref(), Some("test-key-1"));
        assert_eq!(decoded.typ.as_deref(), Some("at+jwt"));
    }

    for empty in [json!(""), json!("  "), json!({}), Value::Null] {
        let mut auth = jwt_auth(JwtAlgorithm::Hs256, TEST_ONLY_HMAC_SECRET, PAYLOAD);
        auth.extra.insert("header".to_owned(), empty);
        let token = sign(&auth).expect("an empty custom header signs");
        assert_eq!(
            decode_header(&token).expect("header").typ.as_deref(),
            Some("JWT")
        );
    }
}

#[test]
fn a_custom_header_never_changes_the_algorithm() {
    for alg in ["none", "RS256", "hs256"] {
        let mut auth = jwt_auth(JwtAlgorithm::Hs256, TEST_ONLY_HMAC_SECRET, PAYLOAD);
        auth.extra
            .insert("header".to_owned(), json!({ "alg": alg }));
        assert_eq!(
            sign(&auth),
            Err(JwtError::HeaderAlgorithmConflict {
                algorithm: JwtAlgorithm::Hs256
            }),
            "alg {alg}"
        );
    }
}

#[test]
fn an_invalid_custom_header_names_the_problem() {
    let mut auth = jwt_auth(JwtAlgorithm::Hs256, TEST_ONLY_HMAC_SECRET, PAYLOAD);
    auth.extra.insert("header".to_owned(), json!("{\"kid\": }"));
    let error = sign(&auth).expect_err("invalid header JSON");
    assert_eq!(error, JwtError::InvalidHeader { line: 1, column: 9 });
    assert!(error.to_string().contains("line 1, column 9"), "{error}");

    for header in [json!("[1]"), json!(42), json!(["kid"])] {
        let mut auth = jwt_auth(JwtAlgorithm::Hs256, TEST_ONLY_HMAC_SECRET, PAYLOAD);
        auth.extra.insert("header".to_owned(), header);
        assert_eq!(sign(&auth), Err(JwtError::HeaderNotObject));
    }

    let mut auth = jwt_auth(JwtAlgorithm::Hs256, TEST_ONLY_HMAC_SECRET, PAYLOAD);
    auth.extra.insert("header".to_owned(), json!({"typ": 7}));
    assert_eq!(sign(&auth), Err(JwtError::HeaderTypNotString));
}

#[test]
fn a_pkcs1_rsa_private_key_signs() {
    let keys = rsa_key_pair();
    let pkcs1 = pkcs1_pem(&keys.private_der);
    assert!(pkcs1.starts_with("-----BEGIN RSA PRIVATE KEY-----"));

    let token = sign(&jwt_auth(JwtAlgorithm::Rs256, &pkcs1, PAYLOAD)).expect("PKCS#1 signs");

    let public_key = DecodingKey::from_rsa_pem(keys.public_pem.as_bytes()).expect("parses");
    assert_eq!(
        verified_claims(&token, &public_key, Algorithm::RS256),
        json!({"sub": "user-42"})
    );
}

#[test]
fn a_private_key_pasted_with_its_certificate_chain_signs() {
    let keys = rsa_key_pair();
    let certificate = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
        .expect("certificate generates")
        .cert
        .pem();
    let public_key = DecodingKey::from_rsa_pem(keys.public_pem.as_bytes()).expect("parses");
    for pem in [
        format!("{}{certificate}", keys.private_pem),
        format!("{certificate}{}", keys.private_pem),
        format!("{}{}", keys.public_pem, keys.private_pem),
    ] {
        let token = sign(&jwt_auth(JwtAlgorithm::Rs256, &pem, PAYLOAD))
            .expect("the private key block signs");
        verified_claims(&token, &public_key, Algorithm::RS256);
    }

    let error = sign(&jwt_auth(JwtAlgorithm::Rs256, &certificate, PAYLOAD))
        .expect_err("a certificate alone cannot sign");
    assert_eq!(
        error,
        JwtError::PublicKey {
            algorithm: JwtAlgorithm::Rs256
        }
    );
}

#[test]
fn an_encrypted_private_key_has_its_own_error() {
    let pkcs8_encrypted = "-----BEGIN ENCRYPTED PRIVATE KEY-----\n\
        dGVzdC1vbmx5LW5vdC1hLXJlYWwta2V5\n\
        -----END ENCRYPTED PRIVATE KEY-----\n";
    let legacy_encrypted = "-----BEGIN RSA PRIVATE KEY-----\n\
        Proc-Type: 4,ENCRYPTED\n\
        DEK-Info: AES-128-CBC,00000000000000000000000000000000\n\
        \n\
        dGVzdC1vbmx5LW5vdC1hLXJlYWwta2V5\n\
        -----END RSA PRIVATE KEY-----\n";
    for (algorithm, pem) in [
        (JwtAlgorithm::Rs256, pkcs8_encrypted),
        (JwtAlgorithm::Es256, pkcs8_encrypted),
        (JwtAlgorithm::Rs256, legacy_encrypted),
    ] {
        let error = sign(&jwt_auth(algorithm, pem, PAYLOAD)).expect_err("encrypted");
        assert_eq!(error, JwtError::EncryptedKey { algorithm });
        assert!(error.to_string().contains("password-protected"), "{error}");
        assert_no_leak(&error, &[pem]);
    }
}
