//! JWT Bearer (PRD REQ-HTTP-06): signing a token from the request's claims with the chosen
//! algorithm and key. Applying it — the `Authorization` header with the chosen prefix, or a
//! query parameter — is the send path's job; this module only makes the token.
//!
//! [`sign`] takes the auth with its `{{variables}}` already resolved. The JOSE header is
//! `alg` (the chosen algorithm) and `typ: JWT`, plus the fields of an optional custom header
//! (`extra["header"]`, as Postman stores it: JSON text or an object). The custom header may
//! replace `typ` (`at+jwt`) but never `alg`: a different `alg` there is refused rather than
//! sent, so the token can never claim an algorithm it was not signed with. The claims are
//! the payload exactly as written, in its order: no `iat`, `exp` or `jti` is added.
//!
//! Keys: HS* sign with the secret's UTF-8 bytes, or with its base64 decoding when Postman's
//! `isSecretBase64Encoded` (`extra`) is `true` or `"true"`. RS* and ES* take a PEM private
//! key: PKCS#8 (`BEGIN PRIVATE KEY`) for both, or PKCS#1 (`BEGIN RSA PRIVATE KEY`) for RSA,
//! unencrypted. A certificate chain pasted with the key is ignored.
//! Signing is `jsonwebtoken`'s (aws-lc-rs backend); nothing here hashes or encodes by hand.
//!
//! Pure: no IO and no logging. The token is a credential, as are the key and the secret:
//! [`JwtError`] holds only the algorithm, a key kind and JSON positions, never a value.

use api_model::{JwtAlgorithm, JwtBearerAuth};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Map, Value};

/// Postman's flag for an HMAC secret given base64-encoded (`extra`).
const BASE64_SECRET_FIELD: &str = "isSecretBase64Encoded";
/// Postman's custom JOSE header fields (`extra`).
const CUSTOM_HEADER_FIELD: &str = "header";

/// The kind of private key a PEM holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    Rsa,
    Ec,
    Ed,
}

impl KeyKind {
    fn label(self) -> &'static str {
        match self {
            KeyKind::Rsa => "an RSA",
            KeyKind::Ec => "an EC",
            KeyKind::Ed => "an Ed25519",
        }
    }
}

/// Why a JWT could not be signed. Every message names the problem and the fix; none holds
/// the key, the secret, a claim or the token, so `Debug` and `Display` are safe to show.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum JwtError {
    #[error(
        "The JWT payload is empty. Enter the claims as a JSON object, e.g. {{\"sub\": \"…\"}}."
    )]
    EmptyPayload,
    #[error("The JWT payload is not valid JSON (line {line}, column {column}). Fix it there.")]
    InvalidPayload { line: usize, column: usize },
    #[error(
        "The JWT payload is {found}, but claims must be a JSON object, e.g. {{\"sub\": \"…\"}}."
    )]
    PayloadNotObject { found: &'static str },
    #[error(
        "The custom JWT header is not valid JSON (line {line}, column {column}). Fix it there."
    )]
    InvalidHeader { line: usize, column: usize },
    #[error("The custom JWT header must be a JSON object, e.g. {{\"kid\": \"…\"}}.")]
    HeaderNotObject,
    #[error("The custom JWT header's \"typ\" must be a string, e.g. \"JWT\".")]
    HeaderTypNotString,
    #[error(
        "The custom JWT header sets a different \"alg\" than {}. Remove \"alg\" from the custom header; the algorithm picker sets it.",
        .algorithm.as_str()
    )]
    HeaderAlgorithmConflict { algorithm: JwtAlgorithm },
    #[error("The JWT secret is empty. Enter the shared secret the server verifies with.")]
    EmptySecret,
    #[error(
        "The JWT secret is marked as base64-encoded but is not valid base64. Fix the secret or turn the option off."
    )]
    InvalidBase64Secret,
    #[error("The JWT private key is empty. {} needs {}.", .algorithm.as_str(), expected_key(*.algorithm))]
    EmptyKey { algorithm: JwtAlgorithm },
    #[error("The JWT private key is not a PEM private key. {} needs {}.", .algorithm.as_str(), expected_key(*.algorithm))]
    MalformedKey { algorithm: JwtAlgorithm },
    #[error("The JWT private key is password-protected, which is not supported. Export it unencrypted (e.g. `openssl pkcs8 -topk8 -nocrypt`); {} needs {}.", .algorithm.as_str(), expected_key(*.algorithm))]
    EncryptedKey { algorithm: JwtAlgorithm },
    #[error("The JWT key is a public key or certificate. {} signs with {}.", .algorithm.as_str(), expected_key(*.algorithm))]
    PublicKey { algorithm: JwtAlgorithm },
    #[error("The JWT key is {} private key, but {} needs {}.", .found.label(), .algorithm.as_str(), expected_key(*.algorithm))]
    WrongKeyType {
        algorithm: JwtAlgorithm,
        found: KeyKind,
    },
    #[error("The JWT key could not sign with {}. It needs {}.", .algorithm.as_str(), expected_key(*.algorithm))]
    KeyRejected { algorithm: JwtAlgorithm },
}

/// What a user should paste as the key for `algorithm`.
fn expected_key(algorithm: JwtAlgorithm) -> &'static str {
    match algorithm {
        JwtAlgorithm::Hs256 | JwtAlgorithm::Hs384 | JwtAlgorithm::Hs512 => "a shared secret",
        JwtAlgorithm::Rs256 | JwtAlgorithm::Rs384 | JwtAlgorithm::Rs512 => {
            "an RSA private key (PEM, at least 2048 bits)"
        }
        JwtAlgorithm::Es256 => "an EC private key on the P-256 curve (PEM, PKCS#8)",
        JwtAlgorithm::Es384 => "an EC private key on the P-384 curve (PEM, PKCS#8)",
    }
}

/// Sign `auth`'s payload into a compact JWT (`header.claims.signature`).
///
/// The returned token is a credential: the caller sends it and masks it, and never logs it.
pub fn sign(auth: &JwtBearerAuth) -> Result<String, JwtError> {
    let claims = parse_claims(&auth.payload)?;
    let header = header(auth)?;
    let key = encoding_key(auth)?;
    // The key was built for `algorithm`'s family, so a failure here is the key's content:
    // an EC key on the other curve, or an RSA key aws-lc refuses (too short). The library's
    // error is dropped: aws-lc's messages are not ours to vouch for.
    jsonwebtoken::encode(&header, &claims, &key).map_err(|_| JwtError::KeyRejected {
        algorithm: auth.algorithm,
    })
}

fn parse_claims(payload: &str) -> Result<Map<String, Value>, JwtError> {
    if payload.trim().is_empty() {
        return Err(JwtError::EmptyPayload);
    }
    // Only the position is kept: serde_json's message can quote the input.
    match serde_json::from_str::<Value>(payload) {
        Ok(Value::Object(claims)) => Ok(claims),
        Ok(other) => Err(JwtError::PayloadNotObject {
            found: json_kind(&other),
        }),
        Err(error) => Err(JwtError::InvalidPayload {
            line: error.line(),
            column: error.column(),
        }),
    }
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn algorithm(algorithm: JwtAlgorithm) -> Algorithm {
    match algorithm {
        JwtAlgorithm::Hs256 => Algorithm::HS256,
        JwtAlgorithm::Hs384 => Algorithm::HS384,
        JwtAlgorithm::Hs512 => Algorithm::HS512,
        JwtAlgorithm::Rs256 => Algorithm::RS256,
        JwtAlgorithm::Rs384 => Algorithm::RS384,
        JwtAlgorithm::Rs512 => Algorithm::RS512,
        JwtAlgorithm::Es256 => Algorithm::ES256,
        JwtAlgorithm::Es384 => Algorithm::ES384,
    }
}

/// `alg` and `typ: JWT`, then the custom header's fields. `alg` and `typ` are typed fields
/// of [`Header`] and everything else goes to its `extras`, so no field is written twice.
fn header(auth: &JwtBearerAuth) -> Result<Header, JwtError> {
    let mut header = Header::new(algorithm(auth.algorithm));
    let Some(mut custom) = custom_header(auth.extra.get(CUSTOM_HEADER_FIELD))? else {
        return Ok(header);
    };
    if let Some(alg) = custom.remove("alg")
        && alg.as_str() != Some(auth.algorithm.as_str())
    {
        return Err(JwtError::HeaderAlgorithmConflict {
            algorithm: auth.algorithm,
        });
    }
    if let Some(typ) = custom.remove("typ") {
        match typ {
            Value::String(typ) => header.typ = Some(typ),
            _ => return Err(JwtError::HeaderTypNotString),
        }
    }
    header.extras =
        serde_json::from_value(Value::Object(custom)).map_err(|_| JwtError::HeaderNotObject)?;
    Ok(header)
}

/// The custom header's fields, or `None` when it is absent or empty.
fn custom_header(value: Option<&Value>) -> Result<Option<Map<String, Value>>, JwtError> {
    let fields = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => return Ok(None),
        Some(Value::String(text)) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(fields)) => fields,
            Ok(_) => return Err(JwtError::HeaderNotObject),
            Err(error) => {
                return Err(JwtError::InvalidHeader {
                    line: error.line(),
                    column: error.column(),
                });
            }
        },
        Some(Value::Object(fields)) => fields.clone(),
        Some(_) => return Err(JwtError::HeaderNotObject),
    };
    Ok((!fields.is_empty()).then_some(fields))
}

fn encoding_key(auth: &JwtBearerAuth) -> Result<EncodingKey, JwtError> {
    let algorithm = auth.algorithm;
    if algorithm.is_hmac() {
        // jsonwebtoken refuses an empty secret too; checking first gives the clearer error.
        if auth.secret_or_key.is_empty() {
            return Err(JwtError::EmptySecret);
        }
        if is_base64_secret(auth) {
            let secret = decode_base64_secret(auth.secret_or_key.trim())
                .ok_or(JwtError::InvalidBase64Secret)?;
            return EncodingKey::from_secret(&secret).map_err(|_| JwtError::InvalidBase64Secret);
        }
        return EncodingKey::from_secret(auth.secret_or_key.as_bytes())
            .map_err(|_| JwtError::EmptySecret);
    }

    // A PEM pasted into a text field often carries blank lines or indentation around it.
    let pem = auth.secret_or_key.trim();
    if pem.is_empty() {
        return Err(JwtError::EmptyKey { algorithm });
    }
    let pem = match private_key_block(pem) {
        Some(block) if is_encrypted(block) => return Err(JwtError::EncryptedKey { algorithm }),
        Some(block) => block,
        None if holds_public_key(pem) => return Err(JwtError::PublicKey { algorithm }),
        None => pem,
    };
    let wanted = if matches!(algorithm, JwtAlgorithm::Es256 | JwtAlgorithm::Es384) {
        KeyKind::Ec
    } else {
        KeyKind::Rsa
    };
    if let Ok(key) = load_pem(pem.as_bytes(), wanted) {
        return Ok(key);
    }
    // Name the key the user pasted when it is a valid private key of another kind.
    let found = [KeyKind::Rsa, KeyKind::Ec, KeyKind::Ed]
        .into_iter()
        .filter(|kind| *kind != wanted)
        .find(|kind| load_pem(pem.as_bytes(), *kind).is_ok());
    Err(match found {
        Some(found) => JwtError::WrongKeyType { algorithm, found },
        None => JwtError::MalformedKey { algorithm },
    })
}

fn load_pem(pem: &[u8], kind: KeyKind) -> jsonwebtoken::errors::Result<EncodingKey> {
    match kind {
        KeyKind::Rsa => EncodingKey::from_rsa_pem(pem),
        KeyKind::Ec => EncodingKey::from_ec_pem(pem),
        KeyKind::Ed => EncodingKey::from_ed_pem(pem),
    }
}

/// The labels of the PEM's `-----BEGIN <label>-----` lines, in order.
fn pem_labels(pem: &str) -> impl Iterator<Item = &str> {
    pem.lines()
        .filter_map(|line| line.trim().strip_prefix("-----BEGIN "))
        .filter_map(|line| line.strip_suffix("-----"))
}

/// The first private key block, from its `BEGIN` line through its `END` line. A key
/// pasted with its certificate chain, before or after it, signs with the key alone:
/// jsonwebtoken reads only the first block of its input.
fn private_key_block(pem: &str) -> Option<&str> {
    let label = pem_labels(pem).find(|label| label.ends_with("PRIVATE KEY"))?;
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let start = pem.find(&begin)?;
    let length = pem.get(start..)?.find(&end)? + end.len();
    pem.get(start..start + length)
}

/// Whether a private key block is password-protected: PKCS#8 `ENCRYPTED PRIVATE KEY`, or a
/// legacy OpenSSL PEM whose `Proc-Type` header says `ENCRYPTED`. Neither can be read
/// without the password, which this auth has no field for.
fn is_encrypted(block: &str) -> bool {
    block.starts_with("-----BEGIN ENCRYPTED PRIVATE KEY-----")
        || block
            .lines()
            .any(|line| line.trim().starts_with("Proc-Type:") && line.contains("ENCRYPTED"))
}

/// Whether the PEM holds a public key or a certificate. Only asked when it holds no private
/// key block: jsonwebtoken loads an RSA public key as an RSA key, and the failure would
/// then only surface as a signing error.
fn holds_public_key(pem: &str) -> bool {
    pem_labels(pem).any(|label| label.ends_with("PUBLIC KEY") || label == "CERTIFICATE")
}

/// Postman writes the flag as a boolean; older exports and hand-edited files as a string.
/// A base64 secret in either alphabet, padded or not: Postman decodes it with Node's
/// `Buffer.from(…, "base64")`, which takes the standard and the URL-safe alphabets alike.
fn decode_base64_secret(secret: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|engine| engine.decode(secret).ok())
}

fn is_base64_secret(auth: &JwtBearerAuth) -> bool {
    match auth.extra.get(BASE64_SECRET_FIELD) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(flag)) => flag.trim().eq_ignore_ascii_case("true"),
        _ => false,
    }
}

#[cfg(test)]
#[path = "jwt_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "jwt_base64_secret_tests.rs"]
mod base64_secret_tests;
