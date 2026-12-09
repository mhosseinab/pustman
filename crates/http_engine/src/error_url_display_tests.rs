//! A URL quoted in an error message never carries its userinfo or query.

use crate::url_for_display;

#[test]
fn test_url_for_display_strips_the_userinfo_and_the_query() {
    assert_eq!(
        url_for_display(
            "wss://alice:token-REDACTED-example@example.test/socket?key=token-REDACTED-example"
        ),
        "wss://example.test/socket"
    );
}

#[test]
fn test_url_for_display_strips_userinfo_from_text_that_is_not_a_url() {
    assert_eq!(
        url_for_display("user:pass@{{host}}:50051/x#frag"),
        "{{host}}:50051/x"
    );
}

#[test]
fn test_url_for_display_keeps_an_at_sign_in_the_path() {
    assert_eq!(
        url_for_display("https://example.test/users/@me"),
        "https://example.test/users/@me"
    );
}
