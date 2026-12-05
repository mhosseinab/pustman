use std::time::{Duration, UNIX_EPOCH};

use api_model::{Auth, Method, OAuth1Auth, OAuth1Placement};

use super::{Freshness, encode, sign};
use crate::auth_pipeline::apply_oauth1;
use crate::request::{Header, RequestBody, ResolvedRequest, SendSettings};
use crate::request_auth::AppliedAuth;

fn request(method: Method, url: &str, headers: Vec<Header>, body: RequestBody) -> ResolvedRequest {
    ResolvedRequest::new(method, url, headers, body, SendSettings::default())
        .expect("test URL parses")
}

fn fixed(nonce: &str, timestamp: &str) -> Freshness {
    Freshness {
        nonce: nonce.to_string(),
        timestamp: timestamp.to_string(),
    }
}

fn header<'a>(request: &'a ResolvedRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str())
}

/// RFC 5849 §3.1's request. The RFC prints a placeholder signature; the value below is
/// HMAC-SHA1 over §3.4.1.1's published base string (RFC errata 2550).
#[test]
fn rfc5849_section_3_1_example_signature_matches() {
    let auth = OAuth1Auth {
        consumer_key: "9djdj82h48djs9d2".into(),
        consumer_secret: "j49sk3j29djd".into(),
        token: "kkk9d7dh3k39sjv7".into(),
        token_secret: "dh893hdasih9".into(),
        realm: Some("Example".into()),
        version: String::new(),
        ..OAuth1Auth::default()
    };
    let mut request = request(
        Method::Post,
        "http://example.com/request?b5=%3D%253D&a3=a&c%40=&a2=r%20b",
        vec![Header::new(
            "Content-Type",
            "application/x-www-form-urlencoded",
        )],
        RequestBody::Bytes(b"c2&a3=2+q".to_vec()),
    );
    let signature = sign(&auth, &mut request, &fixed("7d8f3e4a", "137131201")).expect("signs");

    assert_eq!(signature.signature, "r6/TJjbCOr97/+UU0NsvSne7s5g=");
    assert_eq!(
        header(&request, "Authorization"),
        Some(
            "OAuth realm=\"Example\", oauth_consumer_key=\"9djdj82h48djs9d2\", \
             oauth_nonce=\"7d8f3e4a\", oauth_signature_method=\"HMAC-SHA1\", \
             oauth_timestamp=\"137131201\", oauth_token=\"kkk9d7dh3k39sjv7\", \
             oauth_signature=\"r6%2FTJjbCOr97%2F%2BUU0NsvSne7s5g%3D\""
        )
    );
    assert_eq!(encode("Ladies + Gentlemen"), "Ladies%20%2B%20Gentlemen");
}

/// RFC 5849 §1.2's photo request, signed with HMAC-SHA256; the vector was computed
/// independently (Python `hmac`/`hashlib`) over the same base string.
#[test]
fn hmac_sha256_signature_matches_vector() {
    let auth = OAuth1Auth {
        consumer_key: "dpf43f3p2l4k3l03".into(),
        consumer_secret: "kd94hf93k423kf44".into(),
        token: "nnch734d00sl2jdk".into(),
        token_secret: "pfkkdhi9sl3r4s00".into(),
        signature_method: "HMAC-SHA256".into(),
        ..OAuth1Auth::default()
    };
    let mut request = request(
        Method::Get,
        "http://photos.example.net/photos?file=vacation.jpg&size=original",
        Vec::new(),
        RequestBody::None,
    );
    let signature = sign(
        &auth,
        &mut request,
        &fixed("kllo9940pd9333jh", "1191242096"),
    )
    .expect("signs");
    assert_eq!(
        signature.signature,
        "WVPzl1j6ZsnkIjWr7e3OZ3jkenL57KwaLFhYsroX1hg="
    );
}

#[test]
fn plaintext_signature_is_encoded_secrets() {
    let auth = OAuth1Auth {
        consumer_key: "key".into(),
        consumer_secret: "con&sumer secret".into(),
        token_secret: "tok=en".into(),
        signature_method: "PLAINTEXT".into(),
        ..OAuth1Auth::default()
    };
    let mut request = request(
        Method::Get,
        "https://api.example.test/x",
        Vec::new(),
        RequestBody::None,
    );
    let signature = sign(&auth, &mut request, &fixed("n", "1")).expect("signs");
    assert_eq!(signature.signature, "con%26sumer%20secret&tok%3Den");
    assert!(header(&request, "Authorization").is_some_and(|value| {
        value.contains("oauth_signature=\"con%2526sumer%2520secret%26tok%253Den\"")
    }));
}

#[test]
fn signature_in_query_mode_adds_oauth_params() {
    let auth = OAuth1Auth {
        consumer_key: "dpf43f3p2l4k3l03".into(),
        consumer_secret: "kd94hf93k423kf44".into(),
        token: "nnch734d00sl2jdk".into(),
        token_secret: "pfkkdhi9sl3r4s00".into(),
        signature_method: "HMAC-SHA256".into(),
        add_to: OAuth1Placement::Query,
        ..OAuth1Auth::default()
    };
    let mut request = request(
        Method::Get,
        "http://photos.example.net/photos?file=vacation.jpg&size=original",
        Vec::new(),
        RequestBody::None,
    );
    let signature = sign(
        &auth,
        &mut request,
        &fixed("kllo9940pd9333jh", "1191242096"),
    )
    .expect("signs");

    // The signature does not depend on where the parameters go.
    assert_eq!(
        signature.signature,
        "WVPzl1j6ZsnkIjWr7e3OZ3jkenL57KwaLFhYsroX1hg="
    );
    assert_eq!(header(&request, "Authorization"), None);
    let pairs: Vec<(String, String)> = request
        .url
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    for (name, value) in [
        ("file", "vacation.jpg"),
        ("oauth_consumer_key", "dpf43f3p2l4k3l03"),
        ("oauth_token", "nnch734d00sl2jdk"),
        ("oauth_nonce", "kllo9940pd9333jh"),
        ("oauth_timestamp", "1191242096"),
        ("oauth_signature_method", "HMAC-SHA256"),
        ("oauth_version", "1.0"),
        (
            "oauth_signature",
            "WVPzl1j6ZsnkIjWr7e3OZ3jkenL57KwaLFhYsroX1hg=",
        ),
    ] {
        assert!(
            pairs.contains(&(name.to_string(), value.to_string())),
            "missing {name}"
        );
    }
}

#[test]
fn body_hash_included_for_non_form_bodies() {
    let auth = OAuth1Auth {
        consumer_key: "key".into(),
        include_body_hash: true,
        ..OAuth1Auth::default()
    };
    let mut json = request(
        Method::Post,
        "https://api.example.test/x",
        vec![Header::new("Content-Type", "application/json")],
        RequestBody::Bytes(b"Hello World!".to_vec()),
    );
    sign(&auth, &mut json, &fixed("n", "1")).expect("signs");
    assert!(
        header(&json, "Authorization").is_some_and(
            |value| value.contains("oauth_body_hash=\"Lve95gjOVATpfV8EL5X4nxwjKHE%3D\"")
        )
    );

    let mut form = request(
        Method::Post,
        "https://api.example.test/x",
        vec![Header::new(
            "Content-Type",
            "application/x-www-form-urlencoded",
        )],
        RequestBody::Bytes(b"a=1".to_vec()),
    );
    sign(&auth, &mut form, &fixed("n", "1")).expect("signs");
    assert!(header(&form, "Authorization").is_some_and(|value| !value.contains("oauth_body_hash")));
}

#[test]
fn auth_header_never_logged() {
    let auth = OAuth1Auth {
        consumer_key: "key".into(),
        consumer_secret: "consumer-secret-REDACTED-example".into(),
        token: "token".into(),
        token_secret: "token-secret-REDACTED-example".into(),
        ..OAuth1Auth::default()
    };
    let mut request = request(
        Method::Get,
        "https://api.example.test/x",
        Vec::new(),
        RequestBody::None,
    );
    let freshness = fixed("n", "1");
    let signature = sign(&auth, &mut request, &freshness).expect("signs");
    let header_value = header(&request, "Authorization")
        .expect("header set")
        .to_string();

    let printed = format!(
        "{signature:?} {request:?} {freshness:?} {:?}",
        Auth::OAuth1(auth.clone())
    );
    for secret in [
        signature.signature.as_str(),
        header_value.as_str(),
        "consumer-secret-REDACTED-example",
        "token-secret-REDACTED-example",
    ] {
        assert!(
            !printed.contains(secret),
            "Debug output leaked a credential"
        );
    }

    // The send path registers every credential it put on the wire for redaction.
    let mut wire_secrets = Vec::new();
    let mut sent = self::request(
        Method::Get,
        "https://api.example.test/x",
        Vec::new(),
        RequestBody::None,
    );
    let applied = apply_oauth1(
        &mut sent,
        &auth,
        &|text: &str| text.to_string(),
        UNIX_EPOCH + Duration::from_secs(1),
        &mut wire_secrets,
    );
    assert_eq!(applied, AppliedAuth::Applied);
    let sent_header = header(&sent, "Authorization")
        .expect("header set")
        .to_string();
    assert!(wire_secrets.contains(&sent_header));
    assert!(wire_secrets.contains(&"consumer-secret-REDACTED-example".to_string()));
    assert!(!sent.settings.keep_authorization);
}
