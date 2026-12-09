//! A credential that is only whitespace is no credential.

use std::collections::BTreeMap;

use api_model::Auth;

use crate::{AppliedAuth, RequestBody, ResolvedRequest, SendSettings, apply_auth};

fn resolved_request() -> ResolvedRequest {
    ResolvedRequest::new(
        api_model::Method::Get,
        "https://example.test/",
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a valid request")
}

#[test]
fn test_a_whitespace_only_bearer_token_is_reported_incomplete_and_not_sent() {
    let auth = Auth::Bearer {
        token: Some("{{token}}".to_string()),
        extra: BTreeMap::new(),
    };
    let mut resolved = resolved_request();

    let applied = apply_auth(&mut resolved, &auth, &[], |_| " \t ".to_string());

    assert_eq!(
        applied,
        AppliedAuth::Incomplete {
            kind: "bearer",
            missing: "token"
        }
    );
    assert!(resolved.headers.is_empty(), "{:?}", resolved.headers);
}

#[test]
fn test_whitespace_only_basic_credentials_are_reported_incomplete() {
    let auth = Auth::Basic {
        username: Some("  ".to_string()),
        password: Some(" ".to_string()),
        extra: BTreeMap::new(),
    };
    let mut resolved = resolved_request();

    let applied = apply_auth(&mut resolved, &auth, &[], |value| value.to_string());

    assert!(
        matches!(applied, AppliedAuth::Incomplete { .. }),
        "{applied:?}"
    );
}
