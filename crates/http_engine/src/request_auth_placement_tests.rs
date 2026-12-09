//! An API key in the query replaces a pair of the same name instead of sitting beside
//! it, and a Basic username with a colon — which the server would split at — is never
//! sent.

use std::collections::BTreeMap;

use api_model::{ApiKeyLocation, Auth};

use crate::request_auth::apply_auth;
use crate::{AppliedAuth, RequestBody, ResolvedRequest, SendSettings};

fn resolved_request(url: &str) -> ResolvedRequest {
    ResolvedRequest::new(
        api_model::Method::Get,
        url,
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a valid URL")
}

#[test]
fn test_an_api_key_in_the_query_replaces_a_pair_of_the_same_name() {
    let auth = Auth::ApiKey {
        key: Some("api_key".to_string()),
        value: Some("token-REDACTED-new".to_string()),
        location: Some(ApiKeyLocation::Query),
        extra: BTreeMap::new(),
    };
    let mut resolved = resolved_request("https://example.test/search?page=2&api_key=old&q=a%20b");

    let applied = apply_auth(&mut resolved, &auth, &[], str::to_string);

    assert_eq!(applied, AppliedAuth::Applied);
    assert_eq!(
        resolved.url.query(),
        Some("page=2&q=a%20b&api_key=token-REDACTED-new")
    );
}

#[test]
fn test_a_basic_username_with_a_colon_is_not_sent() {
    let auth = Auth::Basic {
        username: Some("team:alice".to_string()),
        password: Some("pw-REDACTED-example".to_string()),
        extra: BTreeMap::new(),
    };
    let mut resolved = resolved_request("https://example.test/profile");

    let applied = apply_auth(&mut resolved, &auth, &[], str::to_string);

    assert!(
        matches!(applied, AppliedAuth::Unsupported { ref kind } if kind.contains("colon")),
        "{applied:?}"
    );
    assert!(resolved.headers.is_empty(), "no Authorization went on");
}
