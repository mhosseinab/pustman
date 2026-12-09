//! A token is bound to its whole token endpoint, so two tenants or realms on one
//! identity-provider host never share it; a binding an older build stored (the origin
//! alone) still matches that origin.

use api_model::OAuth2Auth;

use super::Provider;

fn auth(token_url: &str) -> OAuth2Auth {
    OAuth2Auth {
        token_url: token_url.to_string(),
        client_id: "client-id-example".to_string(),
        ..OAuth2Auth::default()
    }
}

#[test]
fn test_a_token_from_another_tenant_on_the_same_host_does_not_match() {
    let stored = Provider::of(&auth("https://idp.example.test/tenant-a/oauth2/token"));

    assert!(stored.matches(&auth("https://idp.example.test/tenant-a/oauth2/token?x=1")));
    assert!(!stored.matches(&auth("https://idp.example.test/tenant-b/oauth2/token")));
}

#[test]
fn test_an_origin_only_binding_from_an_older_build_still_matches_its_origin() {
    let legacy = Provider {
        token_origin: "https://idp.example.test".to_string(),
        client_id: "client-id-example".to_string(),
    };

    assert!(legacy.matches(&auth("https://idp.example.test/tenant-a/oauth2/token")));
    assert!(!legacy.matches(&auth("https://idp.other.example.test/oauth2/token")));
}
