use super::*;

#[test]
fn test_an_email_in_a_query_value_has_its_local_part_masked_as_a_userinfo() {
    assert_eq!(
        redact_url(
            "https://example.test/users?email=bob@example.com",
            &SecretValues::new()
        ),
        format!("https://example.test/users?email={MASK}@example.com"),
        "the accepted over-mask: an address is masked like a username-only userinfo"
    );
}
