//! Tests for the OAuth 1.0 model: Postman v2.1 import and export, our JSON, the signature
//! methods the engine cannot sign with, and secret masking.

use serde_json::{Value, json};

use crate::{
    Auth, Collection, ImportLimits, MASK, OAuth1Auth, OAuth1Placement, OAuth1SignatureMethod,
    export_collection, import_collection,
};

fn collection_with_auth(auth: &Value) -> Vec<u8> {
    let document = json!({
        "info": {
            "name": "Signed API",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [],
        "auth": auth
    });
    serde_json::to_vec(&document).expect("the fixture serializes")
}

fn import(auth: &Value) -> (Collection, Vec<String>) {
    let (collection, report) =
        import_collection(&collection_with_auth(auth), &ImportLimits::default())
            .expect("the fixture imports");
    let notes = report
        .problems
        .into_iter()
        .map(|problem| problem.detail)
        .collect();
    (collection, notes)
}

fn string_entry(key: &str, value: &str) -> Value {
    json!({ "key": key, "value": value, "type": "string" })
}

fn boolean_entry(key: &str, value: bool) -> Value {
    json!({ "key": key, "value": value, "type": "boolean" })
}

/// A Postman `oauth1` auth with every field set, in the order the export writes them.
fn postman_oauth1(signature_method: &str) -> Value {
    json!({
        "type": "oauth1",
        "oauth1": [
            string_entry("consumerKey", "dpf43f3p2l4k3l03"),
            string_entry("consumerSecret", "token-REDACTED-consumer"),
            string_entry("token", "nnch734d00sl2jdk"),
            string_entry("tokenSecret", "token-REDACTED-token-secret"),
            string_entry("signatureMethod", signature_method),
            string_entry("version", "1.0"),
            string_entry("realm", "photos"),
            string_entry("nonce", "kllo9940pd9333jh"),
            string_entry("timestamp", "1191242096"),
            string_entry("callback", "https://client.example.test/cb"),
            string_entry("verifier", "hfdp7dh39dks9884"),
            boolean_entry("addParamsToHeader", false),
            boolean_entry("includeBodyHash", true),
            boolean_entry("addEmptyParamsToSign", true)
        ]
    })
}

#[test]
fn postman_oauth1_imports_every_field() {
    let (collection, notes) = import(&postman_oauth1("HMAC-SHA256"));
    let Auth::OAuth1(oauth1) = &collection.auth else {
        panic!(
            "oauth1 maps to the modelled kind, got {:?}",
            collection.auth
        );
    };
    assert_eq!(oauth1.consumer_key, "dpf43f3p2l4k3l03");
    assert_eq!(oauth1.consumer_secret, "token-REDACTED-consumer");
    assert_eq!(oauth1.token, "nnch734d00sl2jdk");
    assert_eq!(oauth1.token_secret, "token-REDACTED-token-secret");
    assert_eq!(oauth1.signature_method, "HMAC-SHA256");
    assert_eq!(
        oauth1.supported_signature_method(),
        Some(OAuth1SignatureMethod::HmacSha256)
    );
    assert_eq!(oauth1.realm.as_deref(), Some("photos"));
    assert_eq!(oauth1.nonce.as_deref(), Some("kllo9940pd9333jh"));
    assert_eq!(oauth1.timestamp.as_deref(), Some("1191242096"));
    assert_eq!(oauth1.version, "1.0");
    assert_eq!(
        oauth1.callback.as_deref(),
        Some("https://client.example.test/cb")
    );
    assert_eq!(oauth1.verifier.as_deref(), Some("hfdp7dh39dks9884"));
    assert_eq!(oauth1.add_to, OAuth1Placement::Body);
    assert!(oauth1.include_body_hash);
    assert_eq!(
        oauth1.extra.get("addEmptyParamsToSign"),
        Some(&Value::Bool(true))
    );
    assert!(notes.is_empty(), "nothing to report: {notes:?}");

    let header = json!({
        "type": "oauth1",
        "oauth1": [ boolean_entry("addParamsToHeader", true) ]
    });
    let (collection, _) = import(&header);
    let Auth::OAuth1(oauth1) = &collection.auth else {
        panic!("a sparse oauth1 maps too");
    };
    assert_eq!(oauth1.add_to, OAuth1Placement::Header);
    assert_eq!(oauth1.signature_method, "HMAC-SHA1", "the default method");
}

#[test]
fn oauth1_round_trips_to_identical_json() {
    let postman = postman_oauth1("HMAC-SHA1");
    let (collection, _) = import(&postman);
    let (bytes, report) = export_collection(&collection);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let exported: Value = serde_json::from_slice(&bytes).expect("the export is JSON");
    assert_eq!(exported["auth"], postman, "Postman out equals Postman in");

    // Our own JSON round-trips too, for every placement.
    for add_to in [
        OAuth1Placement::Header,
        OAuth1Placement::Query,
        OAuth1Placement::Body,
    ] {
        let mut auth = collection.auth.clone();
        if let Auth::OAuth1(oauth1) = &mut auth {
            oauth1.add_to = add_to;
        }
        let ours = serde_json::to_value(&auth).expect("the auth serializes");
        assert_eq!(ours["type"], "oauth1");
        let again: Auth = serde_json::from_value(ours.clone()).expect("the auth reads back");
        assert_eq!(again, auth);
        assert_eq!(serde_json::to_value(&again).expect("serializes"), ours);
    }
}

#[test]
fn rsa_sha1_is_preserved_and_reported_unsupported() {
    let mut postman = postman_oauth1("RSA-SHA1");
    if let Some(Value::Array(entries)) = postman.get_mut("oauth1") {
        entries.push(string_entry("privateKey", "token-REDACTED-private-key"));
    }
    let (collection, notes) = import(&postman);
    let Auth::OAuth1(oauth1) = &collection.auth else {
        panic!("RSA-SHA1 still maps: {:?}", collection.auth);
    };
    assert_eq!(oauth1.signature_method, "RSA-SHA1");
    assert_eq!(oauth1.supported_signature_method(), None);
    assert!(
        notes
            .iter()
            .any(|note| note.contains("RSA-SHA1") && note.contains("not supported")),
        "{notes:?}"
    );
    let (bytes, _) = export_collection(&collection);
    let exported: Value = serde_json::from_slice(&bytes).expect("the export is JSON");
    assert_eq!(
        exported["auth"], postman,
        "the method and key export as given"
    );

    // An unknown name never panics either.
    assert_eq!(OAuth1SignatureMethod::parse("SHA-1-ish"), None);
    assert_eq!(
        OAuth1SignatureMethod::parse("plaintext"),
        Some(OAuth1SignatureMethod::Plaintext)
    );
}

#[test]
fn consumer_and_token_secrets_are_redacted() {
    let mut oauth1 = OAuth1Auth {
        consumer_key: "dpf43f3p2l4k3l03".to_owned(),
        consumer_secret: "token-REDACTED-consumer".to_owned(),
        token: "nnch734d00sl2jdk".to_owned(),
        token_secret: "token-REDACTED-token-secret".to_owned(),
        ..OAuth1Auth::default()
    };
    oauth1.extra.insert(
        "privateKey".to_owned(),
        Value::String("token-REDACTED-private-key".to_owned()),
    );
    oauth1
        .extra
        .insert("addEmptyParamsToSign".to_owned(), Value::Bool(false));
    let mut auth = Auth::OAuth1(oauth1);

    let debug = format!("{auth:?}");
    for secret in [
        "token-REDACTED-consumer",
        "token-REDACTED-token-secret",
        "token-REDACTED-private-key",
    ] {
        assert!(!debug.contains(secret), "Debug leaks {secret}: {debug}");
    }
    assert!(debug.contains(MASK));

    let credentials = auth
        .extended_credentials()
        .expect("OAuth 1.0 is a registered kind");
    assert_eq!(
        credentials,
        vec![
            "token-REDACTED-consumer".to_owned(),
            "token-REDACTED-token-secret".to_owned(),
            "token-REDACTED-private-key".to_owned(),
        ]
    );

    assert!(auth.visit_extended_credentials(|text| *text = MASK.to_owned()));
    auth.visit_history_identities(|text| *text = MASK.to_owned());
    let masked = serde_json::to_string(&auth).expect("serializes");
    for value in ["token-REDACTED", "dpf43f3p2l4k3l03", "nnch734d00sl2jdk"] {
        assert!(
            !masked.contains(value),
            "{value} survives masking: {masked}"
        );
    }
}
