//! Placeholders read as same-length GraphQL variable references.

use super::as_graphql_variables;

#[test]
fn test_each_placeholder_becomes_a_same_length_variable_reference() {
    let text = r#"{ user(id: {{id}}, note: "{{note}}") { name } }"#;
    let checked = as_graphql_variables(text);
    assert_eq!(
        checked,
        r#"{ user(id: $_____, note: "$_______") { name } }"#
    );
    assert_eq!(
        checked.len(),
        text.len(),
        "every offset still points into the text"
    );
}

#[test]
fn test_text_without_placeholders_is_unchanged() {
    assert_eq!(as_graphql_variables("{ é }"), "{ é }");
}
