//! Placeholders next to stray braces.

use super::placeholders;

#[test]
fn test_a_placeholder_inside_triple_braces_is_found() {
    let text = "{{{x}}}";
    let found = placeholders(text);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "x");
    assert_eq!(found[0].range, 1..6);
}

#[test]
fn test_a_placeholder_after_an_unclosed_name_is_still_found() {
    let found = placeholders("{{a{{b}}");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "b");
}
