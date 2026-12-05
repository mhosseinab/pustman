//! Reading a recorded GraphQL send back: History keeps the HTTP request
//! [`to_http_request`] built, and [`from_http_request`] returns the GraphQL request it
//! came from — query, variables as typed, operation name, URL, headers, auth, settings.

use std::collections::BTreeMap;

use api_model::{Auth, Body, GraphQlRequest, ItemId, KeyValue, RawLanguage, RequestSettings};

use super::{GraphQlRestoreError, from_http_request, to_http_request};

fn header(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.to_string(),
        value: Some(value.to_string()),
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    }
}

fn recorded(query: &str, variables: &str, operation_name: Option<&str>) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: "Users".to_string(),
        url: "https://{{host}}/graphql".to_string(),
        headers: vec![header("X-Trace", "{{trace}}")],
        auth: Auth::Bearer {
            token: Some("{{token}}".to_string()),
            extra: BTreeMap::new(),
        },
        query: query.to_string(),
        variables: variables.to_string(),
        operation_name: operation_name.map(str::to_string),
        settings: Some(RequestSettings::default()),
        extra: BTreeMap::new(),
    }
}

#[test]
fn test_a_recorded_graphql_send_reads_back_as_the_request_it_was_built_from() {
    let original = recorded(
        "query Users($id: ID!) { user(id: $id) { name } }\nquery Other { me { id } }",
        "{\n  \"id\": {{userId}},\n  \"tag\": \"{{tag}}\"\n}",
        Some("Users"),
    );
    let http = to_http_request(&original).expect("the variables are JSON once resolved");

    let restored = from_http_request(&http).expect("the recorded body reads back");

    assert_eq!(restored, original);
}

#[test]
fn test_a_placeholder_in_the_query_stays_text() {
    let original = recorded("{ user(name: \"{{name}}\") { id } }", "", None);
    let http = to_http_request(&original).expect("empty variables are fine");

    let restored = from_http_request(&http).expect("the recorded body reads back");

    assert_eq!(restored.query, original.query);
    assert_eq!(restored.variables, "");
    assert_eq!(restored.operation_name, None);
}

fn with_body(text: &str) -> api_model::HttpRequest {
    let mut http =
        to_http_request(&recorded("{ me { id } }", "", None)).expect("the fixture builds");
    http.body = Body::Raw {
        language: RawLanguage::Json,
        text: text.to_string(),
        extra: BTreeMap::new(),
    };
    http
}

#[test]
fn test_a_body_cut_short_is_not_complete_json() {
    assert_eq!(
        from_http_request(&with_body("{\"query\":\"{ me { id")),
        Err(GraphQlRestoreError::NotJson)
    );
    assert_eq!(
        from_http_request(&with_body("not json at all")),
        Err(GraphQlRestoreError::NotJson)
    );
}

#[test]
fn test_a_json_body_without_a_query_is_refused() {
    assert_eq!(
        from_http_request(&with_body("{\"variables\":{}}")),
        Err(GraphQlRestoreError::NoQuery)
    );
    assert_eq!(
        from_http_request(&with_body("[1, 2]")),
        Err(GraphQlRestoreError::NotGraphQlBody)
    );
}

#[test]
fn test_a_request_with_no_raw_body_is_not_a_graphql_body() {
    let mut http = with_body("{}");
    http.body = Body::None;
    assert_eq!(
        from_http_request(&http),
        Err(GraphQlRestoreError::NotGraphQlBody)
    );
}
