//! The one list of credential-like names: what the import report flags and what
//! the variables editor guesses a new variable's kind from.

use super::is_credential_name;

#[test]
fn test_credential_names_are_recognised_whatever_their_case() {
    assert!(is_credential_name("api_key"));
    assert!(is_credential_name("API_KEY"));
    assert!(is_credential_name(" Token "));
    assert!(is_credential_name("client_secret"));
}

#[test]
fn test_ordinary_names_are_not_credentials() {
    assert!(!is_credential_name("base_url"));
    assert!(!is_credential_name("page_size"));
    assert!(!is_credential_name(""));
}

#[test]
fn test_a_new_variable_named_like_any_credential_reads_as_one() {
    use super::looks_like_credential_name;
    for name in [
        "svc_pat",
        "github_token",
        "CLIENT_SECRET_2",
        "db_password",
        "smtp_passwd",
        "myApiKey",
        "service_api_key",
        "signing_private_key",
        "stripe_key",
        "JWT",
    ] {
        assert!(looks_like_credential_name(name), "{name}");
    }
    for name in [
        "page_size",
        "base_url",
        "keyboard",
        "jwt_issuer_url",
        "patch",
    ] {
        assert!(!looks_like_credential_name(name), "{name}");
    }
}

#[test]
fn test_credential_headers_are_recognised_whatever_their_case() {
    use super::is_credential_header;
    assert!(is_credential_header("Authorization"));
    assert!(is_credential_header("X-Api-Key"));
    assert!(!is_credential_header("Accept"));
}
