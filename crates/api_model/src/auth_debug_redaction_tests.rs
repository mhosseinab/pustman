//! `Debug` of an auth or a request never prints a credential.

use std::collections::BTreeMap;

use crate::{ApiKeyLocation, Auth, HttpRequest, KeyValue};

const SECRET: &str = "token-REDACTED-example";

#[test]
fn test_auth_debug_masks_every_credential_and_unmodelled_field() {
    let mut extra = BTreeMap::new();
    extra.insert("privateKey".to_string(), serde_json::json!(SECRET));
    for auth in [
        Auth::Basic {
            username: Some("alice".to_string()),
            password: Some(SECRET.to_string()),
            extra: extra.clone(),
        },
        Auth::Bearer {
            token: Some(SECRET.to_string()),
            extra: extra.clone(),
        },
        Auth::ApiKey {
            key: Some("X-Key".to_string()),
            value: Some(SECRET.to_string()),
            location: Some(ApiKeyLocation::Header),
            extra,
        },
        Auth::Unsupported(serde_json::json!({ "type": "hawk", "authKey": SECRET })),
    ] {
        let debug = format!("{auth:?}");
        assert!(!debug.contains(SECRET), "{debug}");
    }
}

#[test]
fn test_http_request_debug_prints_no_value_body_query_or_userinfo() {
    let mut request: HttpRequest = serde_json::from_value(serde_json::json!({
        "id": "01BX5ZZKBKACTAV9WEVGEMMVRZ",
        "name": "Profile",
        "method": "GET",
        "url": format!("https://user:{SECRET}@example.test/profile?key={SECRET}"),
    }))
    .expect("a request");
    request.headers.push(KeyValue {
        key: "Authorization".to_string(),
        value: Some(SECRET.to_string()),
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    });
    request.auth = Auth::Bearer {
        token: Some(SECRET.to_string()),
        extra: BTreeMap::new(),
    };

    let debug = format!("{request:?}");

    assert!(!debug.contains(SECRET), "{debug}");
    assert!(debug.contains("example.test/profile"), "{debug}");
    assert!(debug.contains("Authorization"), "{debug}");
}
