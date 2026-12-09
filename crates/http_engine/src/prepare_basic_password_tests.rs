//! A literal Basic password typed into the Auth tab is masked wherever the send is
//! redacted, not only its base64 `Authorization` form: a server can echo it in plain text.

use std::collections::BTreeMap;

use api_model::{Auth, Body, HttpRequest, ItemId, Method, redact_text};
use secrets::{MemorySecretStore, SecretKey};
use variables::{DynamicValues, ScopeKind, ScopeStack};

use crate::prepare;

fn no_key(_kind: ScopeKind, _name: &str) -> Option<SecretKey> {
    None
}

fn basic_request(username: &str, password: &str) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "basic password test".to_string(),
        method: Method::Get,
        url: "https://example.test/me".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Basic {
            username: Some(username.to_string()),
            password: Some(password.to_string()),
            extra: BTreeMap::new(),
        },
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn test_a_literal_basic_password_echoed_in_a_body_is_masked() {
    let prepared = prepare(
        &basic_request("alice", "pw-REDACTED-example"),
        &[],
        &ScopeStack::new(),
        &MemorySecretStore::new(),
        &no_key,
        &mut DynamicValues::new(),
    )
    .expect("the request prepares");

    let echoed = redact_text(
        r#"{"user":"alice","password":"pw-REDACTED-example"}"#,
        &prepared.secrets_used,
    );

    assert!(
        !echoed.contains("pw-REDACTED-example"),
        "the plain password is masked: {echoed}"
    );
    assert!(echoed.contains("alice"), "the username is not a secret");
}
