//! A value that is exactly one `{{name}}` reference is told apart from any value that
//! carries literal text of its own (the masked credential fields show the first
//! in clear).

use super::{is_single_reference, is_unmaskable_reference, single_reference};

#[test]
fn test_only_a_reference_shaped_like_a_variable_name_is_unmaskable() {
    assert!(is_unmaskable_reference("{{api_key}}"));
    assert!(is_unmaskable_reference("{{$guid}}"));
    assert!(is_unmaskable_reference("{{svc.token-2}}"));
    assert!(!is_unmaskable_reference("{{p@ss w0rd}}"));
    assert!(!is_unmaskable_reference("{{hunter2!}}"));
    assert!(!is_unmaskable_reference("abc{{x}}"));
}

#[test]
fn test_a_lone_reference_names_its_variable() {
    assert_eq!(single_reference("{{api_key}}"), Some("api_key"));
    assert_eq!(single_reference("  {{token}} "), Some("token"));
}

#[test]
fn test_literal_text_around_a_reference_is_not_a_reference() {
    assert!(!is_single_reference("abc{{x}}"));
    assert!(!is_single_reference("{{x}}abc"));
    assert!(!is_single_reference("Bearer {{token}}"));
}

#[test]
fn test_two_references_or_none_are_not_a_single_reference() {
    assert!(!is_single_reference("{{a}}{{b}}"));
    assert!(!is_single_reference("plain-secret-REDACTED-example"));
    assert!(!is_single_reference(""));
    assert!(!is_single_reference("{{}}"));
    assert!(!is_single_reference("{{a{{b}}"));
}
