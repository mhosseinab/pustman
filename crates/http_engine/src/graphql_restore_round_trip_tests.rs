//! A recorded GraphQL body is read back only when it round-trips (a security review finding):
//! a variables value that is one whole `{{placeholder}}` comes back whole, and a body the
//! reading would get wrong — a duplicate key, a placeholder across two fields, a method
//! other than POST — is refused, so History opens it as HTTP with a note instead of
//! reopening an altered request.

use std::collections::BTreeMap;

use api_model::{Auth, Body, GraphQlRequest, HttpRequest, ItemId, Method, RawLanguage};

use super::{GraphQlRestoreError, from_http_request, to_http_request};

fn sent(query: &str, variables: &str, operation_name: Option<&str>) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: "Users".to_string(),
        url: "https://graphql.example.test/graphql".to_string(),
        headers: Vec::new(),
        auth: Auth::None,
        query: query.to_string(),
        variables: variables.to_string(),
        operation_name: operation_name.map(str::to_string),
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn with_body(text: &str) -> HttpRequest {
    let mut http = to_http_request(&sent("{ me { id } }", "", None)).expect("the fixture builds");
    http.body = Body::Raw {
        language: RawLanguage::Json,
        text: text.to_string(),
        extra: BTreeMap::new(),
    };
    http
}

#[test]
fn test_variables_that_are_one_whole_placeholder_come_back_whole() {
    let original = sent("query Users { users { id } }", "{{vars}}", Some("Users"));
    let http = to_http_request(&original).expect("a whole-value placeholder is valid");

    let restored = from_http_request(&http).expect("the recorded body reads back");

    assert_eq!(restored.variables, "{{vars}}");
    assert_eq!(restored, original);
}

#[test]
fn test_a_whole_placeholder_as_the_last_field_comes_back_whole() {
    let original = sent("{ me { id } }", "{{vars}}", None);
    let http = to_http_request(&original).expect("a whole-value placeholder is valid");

    assert_eq!(from_http_request(&http), Ok(original));
}

#[test]
fn test_variables_come_back_without_their_surrounding_whitespace() {
    let original = sent("{ me { id } }", "\n  {\"id\": 1}  \n", None);
    let http = to_http_request(&original).expect("the variables are JSON");

    let restored = from_http_request(&http).expect("the recorded body reads back");

    assert_eq!(restored.variables, "{\"id\": 1}");
}

#[test]
fn test_a_body_with_a_duplicate_key_is_refused() {
    assert_eq!(
        from_http_request(&with_body(
            r#"{"query":"{ me { id } }","query":"{ admin { secrets } }"}"#
        )),
        Err(GraphQlRestoreError::NotGraphQlBody)
    );
}

#[test]
fn test_a_placeholder_across_two_fields_is_refused() {
    let restored = from_http_request(&with_body(
        r#"{"query":"query A { a(x: \"{{b","operationName":"c}}\") }"}"#,
    ));
    assert!(
        restored.is_err(),
        "a placeholder running across two fields never reopens as GraphQL: {restored:?}"
    );
}

#[test]
fn test_a_body_sent_with_another_method_is_refused() {
    let mut http = to_http_request(&sent("{ me { id } }", "", None)).expect("the fixture builds");
    http.method = Method::Put;
    assert_eq!(
        from_http_request(&http),
        Err(GraphQlRestoreError::NotGraphQlBody)
    );
}
