//! Which auth a send uses when the request and its ancestors disagree: the request's own
//! "no auth" stops the inherited one, and the request's own kind beats an ancestor's.

use std::collections::BTreeMap;

use api_model::Auth;

use crate::{AppliedAuth, RequestBody, ResolvedRequest, SendSettings, apply_auth};

fn resolved_request() -> ResolvedRequest {
    ResolvedRequest::new(
        api_model::Method::Get,
        "https://example.test/orders",
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a valid request")
}

fn bearer(token: &str) -> Auth {
    Auth::Bearer {
        token: Some(token.to_string()),
        extra: BTreeMap::new(),
    }
}

#[test]
fn a_requests_own_no_auth_stops_the_inherited_auth() {
    let collection_auth = bearer("token-REDACTED-collection");
    let mut resolved = resolved_request();

    let applied = apply_auth(&mut resolved, &Auth::None, &[&collection_auth], |value| {
        value.to_string()
    });

    assert_eq!(applied, AppliedAuth::None);
    assert!(
        resolved.headers.is_empty(),
        "no credential from the collection went on the request: {:?}",
        resolved
            .headers
            .iter()
            .map(|header| &header.name)
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_requests_own_auth_wins_over_its_ancestors() {
    let folder_auth = bearer("token-REDACTED-folder");
    let collection_auth = Auth::Basic {
        username: Some("collection".to_string()),
        password: Some("secret".to_string()),
        extra: BTreeMap::new(),
    };
    let mut resolved = resolved_request();

    apply_auth(
        &mut resolved,
        &bearer("token-REDACTED-own"),
        &[&folder_auth, &collection_auth],
        |value| value.to_string(),
    );

    assert_eq!(resolved.headers.len(), 1);
    assert_eq!(resolved.headers[0].value, "Bearer token-REDACTED-own");
}

#[test]
fn an_inheriting_request_takes_the_nearest_ancestors_auth() {
    let folder_auth = bearer("token-REDACTED-folder");
    let collection_auth = bearer("token-REDACTED-collection");
    let mut resolved = resolved_request();

    apply_auth(
        &mut resolved,
        &Auth::Inherit,
        &[&folder_auth, &collection_auth],
        |value| value.to_string(),
    );

    assert_eq!(resolved.headers.len(), 1);
    assert_eq!(resolved.headers[0].value, "Bearer token-REDACTED-folder");
}
