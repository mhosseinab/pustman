use super::*;

fn schema() -> GraphQlSchema {
    crate::graphql_schema::parse_introspection(
        br#"{"data":{"__schema":{
  "queryType":{"name":"Query"},"mutationType":null,"subscriptionType":null,
  "types":[
    {"kind":"OBJECT","name":"Query","fields":[
      {"name":"country","args":[],"type":{"kind":"OBJECT","name":"Country"}},
      {"name":"node","args":[],"type":{"kind":"INTERFACE","name":"Node"}}]},
    {"kind":"OBJECT","name":"Country","fields":[
      {"name":"name","args":[],"type":{"kind":"SCALAR","name":"String"}}]},
    {"kind":"INTERFACE","name":"Node","fields":[
      {"name":"id","args":[],"type":{"kind":"SCALAR","name":"String"}}],
     "possibleTypes":[{"kind":"OBJECT","name":"Country"}]},
    {"kind":"SCALAR","name":"String"}
  ]}}}"#,
    )
    .expect("fixture schema parses")
}

fn messages(document: &str) -> Vec<String> {
    validate(&schema(), document)
        .into_iter()
        .map(|diagnostic| diagnostic.message)
        .collect()
}

#[test]
fn typename_valid_on_any_selection() {
    assert!(
        messages("{ __typename country { __typename name } node { __typename id } }").is_empty()
    );
    assert!(messages("fragment F on Node { __typename }").is_empty());
}

#[test]
fn schema_meta_field_only_on_query_root() {
    assert!(messages("{ __schema { queryType { name } } }").is_empty());
    assert_eq!(
        messages("{ country { __schema { queryType { name } } } }"),
        ["Cannot query field \"__schema\" on type \"Country\"."]
    );
}

#[test]
fn type_meta_field_requires_name() {
    assert!(messages(r#"{ __type(name: "Country") { name } }"#).is_empty());
    assert_eq!(
        messages("{ __type { name } }"),
        ["Field \"__type\" argument \"name\" of type \"String!\" is required but not provided."]
    );
    assert_eq!(
        messages(r#"{ country { __type(name: "Country") { name } } }"#),
        ["Cannot query field \"__type\" on type \"Country\"."]
    );
}

#[test]
fn unknown_double_underscore_field_is_reported() {
    assert_eq!(
        messages("{ country { __typenam } }"),
        ["Cannot query field \"__typenam\" on type \"Country\"."]
    );
}

#[test]
fn typename_is_completed() {
    let document = "{ country { __ } }";
    let cursor = "{ country { __".len();
    let items = completions(&schema(), document, cursor).items;
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, ["__typename"]);
    assert_eq!(
        items.first().and_then(|item| item.detail.as_deref()),
        Some("String!")
    );

    let hovered = hover(&schema(), &document.replace("__ ", "__typename "), cursor)
        .expect("hover on __typename");
    assert!(hovered.contents.starts_with("__typename: String!\n\n"));
}
