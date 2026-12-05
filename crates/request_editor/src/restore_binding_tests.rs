//! A bound tab's saved draft names its workspace, and only an exact wrapper is read as
//! one.

use serde_json::{Map, Value, json};

use super::{HTTP_DRAFT_FIELD, unwrap, wrap};

fn fields(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(fields) => fields,
        _ => Map::new(),
    }
}

fn read_back(saved: Option<String>) -> Map<String, Value> {
    fields(
        saved
            .and_then(|saved| serde_json::from_str(&saved).ok())
            .unwrap_or(Value::Null),
    )
}

#[test]
fn test_a_bound_draft_comes_back_with_its_workspace_key() {
    let draft = json!({"id": "request"});
    let mut read = read_back(wrap(HTTP_DRAFT_FIELD, &draft, Some("workspace.key")));
    assert_eq!(
        unwrap(&mut read, HTTP_DRAFT_FIELD),
        Some((draft, Some("workspace.key".to_string())))
    );
}

#[test]
fn test_an_unbound_wrapper_comes_back_with_no_workspace_key() {
    let draft = json!({"id": "request"});
    let mut read = read_back(wrap("graphql_draft", &draft, None));
    assert_eq!(unwrap(&mut read, "graphql_draft"), Some((draft, None)));
}

#[test]
fn test_a_bare_request_document_is_not_read_as_a_wrapper() {
    let mut read = fields(json!({"id": "request", "workspace_key": "workspace.key"}));
    assert_eq!(unwrap(&mut read, HTTP_DRAFT_FIELD), None);
}

#[test]
fn test_a_wrapper_with_any_other_field_or_a_non_string_key_is_not_read() {
    let mut extra = fields(json!({"http_draft": {}, "workspace_key": "k", "more": 1}));
    assert_eq!(unwrap(&mut extra, HTTP_DRAFT_FIELD), None);
    let mut numeric = fields(json!({"http_draft": {}, "workspace_key": 7}));
    assert_eq!(unwrap(&mut numeric, HTTP_DRAFT_FIELD), None);
}

#[test]
fn test_another_kinds_wrapper_is_not_read_as_this_one() {
    let mut graphql = fields(json!({"graphql_draft": {}, "workspace_key": "k"}));
    assert_eq!(unwrap(&mut graphql, HTTP_DRAFT_FIELD), None);
}
