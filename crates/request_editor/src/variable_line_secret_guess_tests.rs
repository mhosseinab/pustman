//! Whether "Set it…" adds an undefined name as a Secret: each rule is
//! proved by a name only that rule catches, so deleting any one branch fails its test.

use api_model::{Auth, HttpRequest, KeyValue};

use super::new_variable_is_secret;

fn row(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.to_string(),
        value: Some(value.to_string()),
        description: None,
        enabled: true,
        extra: Default::default(),
    }
}

fn request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.url = "https://api.example.test/orders?limit={{page_size}}".to_string();
    request.params = vec![row("limit", "{{page_size}}")];
    request
}

#[test]
fn test_a_name_used_in_a_bearer_token_is_a_secret() {
    let mut request = request();
    request.auth = Auth::Bearer {
        token: Some("{{svc}}".to_string()),
        extra: Default::default(),
    };
    assert!(new_variable_is_secret("svc", &request));
}

#[test]
fn test_a_name_that_reads_as_a_credential_is_a_secret_wherever_it_is_used() {
    let mut request = request();
    request.headers = vec![row("Authorization", "Bearer {{svc_pat}}")];
    assert!(new_variable_is_secret("svc_pat", &request));
    // The same name used nowhere a credential goes is still a secret by its name.
    assert!(new_variable_is_secret("svc_pat", &self::request()));
}

#[test]
fn test_a_name_used_in_a_credential_header_is_a_secret() {
    let mut request = request();
    request.headers = vec![row("X-Api-Key", "{{k1}}")];
    assert!(new_variable_is_secret("k1", &request));
    request.headers = vec![row("Accept", "{{k1}}")];
    assert!(!new_variable_is_secret("k1", &request));
}

#[test]
fn test_a_name_used_in_a_credential_named_query_parameter_is_a_secret() {
    let mut request = request();
    request.params.push(row("access_token", "{{q1}}"));
    assert!(new_variable_is_secret("q1", &request));
}

#[test]
fn test_a_name_used_as_the_url_password_is_a_secret() {
    let mut request = request();
    request.url = "https://deploy:{{p1}}@api.example.test/orders".to_string();
    assert!(new_variable_is_secret("p1", &request));
    request.url = "https://api.example.test/{{p1}}".to_string();
    assert!(!new_variable_is_secret("p1", &request));
}

#[test]
fn test_a_plain_name_used_nowhere_secret_is_a_default() {
    assert!(!new_variable_is_secret("page_size", &request()));
}
