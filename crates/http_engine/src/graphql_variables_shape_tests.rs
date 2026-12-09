//! GraphQL variables are one JSON object (or `null`); any other JSON value is refused
//! before the send, pointing at where the value starts.

use std::collections::BTreeMap;

use api_model::{Auth, GraphQlRequest, ItemId};

use super::{GraphQlError, to_http_request};

fn with_variables(variables: &str) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: "graphql test".to_string(),
        url: "https://example.test/graphql".to_string(),
        headers: Vec::new(),
        auth: Auth::Inherit,
        query: "{ viewer { id } }".to_string(),
        variables: variables.to_string(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

#[test]
fn test_variables_that_are_an_object_or_null_are_accepted() {
    for variables in [r#"{"id": {{id}}}"#, "null", "  {}  "] {
        assert!(
            to_http_request(&with_variables(variables)).is_ok(),
            "{variables:?} is accepted"
        );
    }
}

#[test]
fn test_variables_that_are_one_placeholder_are_accepted() {
    assert!(to_http_request(&with_variables(" {{payload}}\n")).is_ok());
}

#[test]
fn test_variables_that_are_an_array_are_refused_at_their_start() {
    assert_eq!(
        to_http_request(&with_variables("\n  [1, 2]")),
        Err(GraphQlError::InvalidVariables {
            line: 2,
            column: 3,
            reason: "expected an object, found an array".to_string(),
        })
    );
}

#[test]
fn test_variables_that_are_a_scalar_are_refused() {
    for (variables, kind) in [
        ("42", "a number"),
        ("\"x\"", "a string"),
        ("true", "a boolean"),
    ] {
        assert_eq!(
            to_http_request(&with_variables(variables)),
            Err(GraphQlError::InvalidVariables {
                line: 1,
                column: 1,
                reason: format!("expected an object, found {kind}"),
            }),
            "{variables:?} is refused"
        );
    }
}
