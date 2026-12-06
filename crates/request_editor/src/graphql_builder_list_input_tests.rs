//! An input field under a list-typed input (`options.sort.order`, `sort: [SortOptions]`)
//! is written into the list's first element, so the Variables keep the declared shape.

use http_engine::graphql_builder::{RootKind, SelectionPath};
use http_engine::graphql_schema::{GraphQlSchema, parse_introspection};

use super::{JsonStep, input_field_steps, set_nested_json};

fn schema() -> GraphQlSchema {
    parse_introspection(
        br#"{"data":{"__schema":{
  "queryType":{"name":"Query"},"mutationType":null,"subscriptionType":null,
  "types":[
    {"kind":"OBJECT","name":"Query","fields":[
      {"name":"posts","args":[
        {"name":"options","type":{"kind":"INPUT_OBJECT","name":"PageQueryOptions"}}],
       "type":{"kind":"SCALAR","name":"String"}}]},
    {"kind":"INPUT_OBJECT","name":"PageQueryOptions","inputFields":[
      {"name":"paginate","type":{"kind":"INPUT_OBJECT","name":"PaginateOptions"}},
      {"name":"sort","type":{"kind":"NON_NULL","ofType":{"kind":"LIST","ofType":{"kind":"INPUT_OBJECT","name":"SortOptions"}}}}]},
    {"kind":"INPUT_OBJECT","name":"PaginateOptions","inputFields":[
      {"name":"limit","type":{"kind":"SCALAR","name":"Int"}}]},
    {"kind":"INPUT_OBJECT","name":"SortOptions","inputFields":[
      {"name":"field","type":{"kind":"SCALAR","name":"String"}},
      {"name":"order","type":{"kind":"ENUM","name":"SortOrderEnum"}}]},
    {"kind":"ENUM","name":"SortOrderEnum","enumValues":[{"name":"ASC"},{"name":"DESC"}]},
    {"kind":"SCALAR","name":"String"},{"kind":"SCALAR","name":"Int"}
  ]}}}"#,
    )
    .expect("fixture schema parses")
}

fn options(argument: &str) -> SelectionPath {
    SelectionPath {
        root: RootKind::Query,
        fields: vec![String::from("posts")],
        argument: Some(argument.to_string()),
    }
}

fn written(current: Option<&str>, argument: &str, value: serde_json::Value) -> serde_json::Value {
    let path = options(argument);
    let text = set_nested_json(current, &input_field_steps(&schema(), &path), value);
    serde_json::from_str(&text).expect("compact JSON")
}

#[test]
fn test_an_input_field_under_a_list_input_lands_in_its_first_element() {
    let path = options("options.sort.order");
    assert_eq!(
        input_field_steps(&schema(), &path),
        vec![
            JsonStep::Key("sort"),
            JsonStep::First,
            JsonStep::Key("order")
        ]
    );
    assert_eq!(
        written(None, "options.sort.order", serde_json::json!("DESC")),
        serde_json::json!({ "sort": [{ "order": "DESC" }] })
    );
}

#[test]
fn test_a_second_list_input_field_joins_the_same_element_and_keeps_the_others() {
    let current = r#"{"paginate":{"limit":5},"sort":[{"field":"id"},{"field":"title"}]}"#;
    assert_eq!(
        written(
            Some(current),
            "options.sort.order",
            serde_json::json!("ASC")
        ),
        serde_json::json!({
            "paginate": { "limit": 5 },
            "sort": [{ "field": "id", "order": "ASC" }, { "field": "title" }]
        })
    );
}

#[test]
fn test_an_object_where_the_list_belongs_becomes_a_one_element_list() {
    let current = r#"{"sort":{"field":"id"}}"#;
    assert_eq!(
        written(
            Some(current),
            "options.sort.field",
            serde_json::json!("title")
        ),
        serde_json::json!({ "sort": [{ "field": "title" }] })
    );
}

#[test]
fn test_input_fields_outside_lists_still_nest_as_objects() {
    assert_eq!(
        written(None, "options.paginate.limit", serde_json::json!(5)),
        serde_json::json!({ "paginate": { "limit": 5 } })
    );
}
