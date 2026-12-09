//! A current OAuth 2.0 auth that happens to keep an `extra` entry named like its tag is
//! read as itself, not re-mapped as a legacy raw Postman auth that would drop its fields
//! and its stored-token reference.

use serde_json::json;

use crate::Auth;

#[test]
fn test_an_extra_key_named_like_the_tag_does_not_remap_a_current_oauth2_auth() {
    let auth: Auth = serde_json::from_value(json!({
        "type": "oauth2",
        "token_url": "https://idp.example.test/token",
        "client_id": "client-id-example",
        "token_ref": "oauth2-token-ref-example",
        "oauth2": [{ "key": "addTokenTo", "value": "header" }],
    }))
    .expect("the auth reads");

    let Auth::OAuth2(oauth2) = auth else {
        panic!("expected OAuth 2.0, got {auth:?}");
    };
    assert_eq!(oauth2.token_url, "https://idp.example.test/token");
    assert!(
        oauth2.token_ref.is_some(),
        "the stored-token reference is kept"
    );
}
