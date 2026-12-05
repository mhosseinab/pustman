//! The refused-secret warning says why a value cannot be masked, after the sentence the
//! Console has always shown.

use api_model::{MASK_CHAR, MIN_SECRET_CHARS, SecretValues};

use super::refused_secrets_notice;

#[test]
fn test_no_refused_secret_means_no_warning() {
    assert_eq!(refused_secrets_notice(0), None);
}

#[test]
fn test_one_refused_secret_is_named_with_the_rule_it_broke() {
    let notice = refused_secrets_notice(1).expect("one refusal warns");
    assert!(
        notice.starts_with("1 secret value cannot be masked and appears unmasked. "),
        "{notice}"
    );
    assert!(
        notice.contains(&format!("at least {MIN_SECRET_CHARS} characters")),
        "{notice}"
    );
    assert!(
        notice.contains(&format!("use a longer secret without {MASK_CHAR}")),
        "{notice}"
    );
}

#[test]
fn test_several_refused_secrets_are_counted_with_the_same_reason() {
    let notice = refused_secrets_notice(3).expect("three refusals warn");
    assert!(
        notice.starts_with("3 secret values cannot be masked and appear unmasked. "),
        "{notice}"
    );
    assert!(notice.contains("use a longer secret"), "{notice}");
}

#[test]
fn test_the_stated_minimum_is_the_one_secret_values_enforces() {
    let too_short = "x".repeat(MIN_SECRET_CHARS - 1);
    let long_enough = "x".repeat(MIN_SECRET_CHARS);
    let secrets = SecretValues::from_values([too_short, long_enough]);
    assert_eq!(
        secrets.refused_count(),
        1,
        "only the value under the stated minimum is refused"
    );
}

#[test]
fn test_a_long_value_holding_the_mask_character_is_refused_as_the_notice_says() {
    let notice = refused_secrets_notice(1).expect("one refusal warns");
    assert!(
        notice.contains(&format!("without the mask character {MASK_CHAR}")),
        "{notice}"
    );
    let holds_mask = format!("token-REDACTED{MASK_CHAR}example");
    let secrets = SecretValues::from_values([holds_mask]);
    assert_eq!(
        secrets.refused_count(),
        1,
        "a value long enough but holding {MASK_CHAR} is refused, the second rule the notice names"
    );
}
