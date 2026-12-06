//! A ticked field that returns an object always gets a selection set, so the builder
//! never writes a query the server rejects for a missing sub-selection.

use super::*;

fn schema() -> GraphQlSchema {
    crate::graphql_schema::parse_introspection(
        br#"{"data":{"__schema":{
  "queryType":{"name":"Query"},"mutationType":{"name":"Mutation"},"subscriptionType":null,
  "types":[
    {"kind":"OBJECT","name":"Query","fields":[
      {"name":"posts","args":[
        {"name":"options","type":{"kind":"INPUT_OBJECT","name":"PageQueryOptions"}}],
       "type":{"kind":"OBJECT","name":"PostsPage"}},
      {"name":"count","args":[],"type":{"kind":"SCALAR","name":"Int"}}]},
    {"kind":"OBJECT","name":"Mutation","fields":[
      {"name":"createPost","args":[
        {"name":"input","type":{"kind":"NON_NULL","ofType":{"kind":"INPUT_OBJECT","name":"CreatePostInput"}}}],
       "type":{"kind":"OBJECT","name":"Post"}},
      {"name":"abortMigration","args":[
        {"name":"input","type":{"kind":"NON_NULL","ofType":{"kind":"INPUT_OBJECT","name":"AbortInput"}}}],
       "type":{"kind":"OBJECT","name":"AbortPayload"}}]},
    {"kind":"OBJECT","name":"PostsPage","fields":[
      {"name":"data","args":[],"type":{"kind":"LIST","ofType":{"kind":"OBJECT","name":"Post"}}}]},
    {"kind":"OBJECT","name":"Post","fields":[
      {"name":"title","args":[],"type":{"kind":"SCALAR","name":"String"}},
      {"name":"id","args":[],"type":{"kind":"SCALAR","name":"ID"}}]},
    {"kind":"OBJECT","name":"AbortPayload","fields":[
      {"name":"summary","args":[
        {"name":"format","type":{"kind":"NON_NULL","ofType":{"kind":"SCALAR","name":"String"}}}],
       "type":{"kind":"SCALAR","name":"String"}},
      {"name":"clientMutationId","args":[],"type":{"kind":"SCALAR","name":"String"}}]},
    {"kind":"INPUT_OBJECT","name":"PageQueryOptions","inputFields":[
      {"name":"search","type":{"kind":"SCALAR","name":"String"}}]},
    {"kind":"INPUT_OBJECT","name":"CreatePostInput","inputFields":[
      {"name":"title","type":{"kind":"SCALAR","name":"String"}}]},
    {"kind":"INPUT_OBJECT","name":"AbortInput","inputFields":[
      {"name":"migrationId","type":{"kind":"SCALAR","name":"ID"}}]},
    {"kind":"SCALAR","name":"ID"},{"kind":"SCALAR","name":"String"},{"kind":"SCALAR","name":"Int"}
  ]}}}"#,
    )
    .expect("fixture schema parses")
}

fn path(root: RootKind, fields: &[&str], argument: Option<&str>) -> SelectionPath {
    SelectionPath {
        root,
        fields: fields.iter().map(|name| name.to_string()).collect(),
        argument: argument.map(str::to_string),
    }
}

fn assert_parses_with_selection(query: &str, field: &str) {
    assert!(selected_paths(query).is_ok(), "the query parses: {query:?}");
    let after = query
        .split_once(field)
        .map(|(_, rest)| rest)
        .unwrap_or_else(|| panic!("{field:?} in {query:?}"));
    let after = after.split_once(')').map_or(after, |(_, rest)| rest);
    assert!(
        after.trim_start().starts_with('{'),
        "{field:?} has a selection set: {query:?}"
    );
}

#[test]
fn test_ticking_a_mutation_argument_selects_a_leaf_of_its_payload() {
    let edit = toggle(
        &schema(),
        "",
        "",
        &path(RootKind::Mutation, &["abortMigration"], Some("input")),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "mutation($input: AbortInput!) {\n  abortMigration(input: $input) {\n    clientMutationId\n  }\n}"
    );
    assert_parses_with_selection(&edit.query, "abortMigration");
}

#[test]
fn test_ticking_an_object_field_prefers_its_id() {
    let edit = toggle(
        &schema(),
        "",
        "",
        &path(RootKind::Mutation, &["createPost"], Some("input")),
    )
    .expect("ticks");
    assert!(
        edit.query
            .contains("createPost(input: $input) {\n    id\n  }"),
        "{:?}",
        edit.query
    );
}

#[test]
fn test_an_object_without_leaf_fields_selects_its_typename() {
    let query = "query {\n  count\n}";
    let edit = toggle(
        &schema(),
        query,
        "{}",
        &path(RootKind::Query, &["posts"], Some("options")),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query($options: PageQueryOptions) {\n  count\n  posts(options: $options) {\n    __typename\n  }\n}"
    );
    assert_parses_with_selection(&edit.query, "posts");
}

#[test]
fn test_ticking_a_leaf_inside_an_object_adds_no_stand_in() {
    let edit = toggle(
        &schema(),
        "{ posts { data { title } } }",
        "",
        &path(RootKind::Query, &["posts", "data", "id"], None),
    )
    .expect("ticks");
    assert_eq!(edit.query, "{ posts { data { title id } } }");
}

#[test]
fn test_ticking_an_argument_of_a_selected_field_keeps_its_selection() {
    let edit = toggle(
        &schema(),
        "{ posts { data { title } } }",
        "",
        &path(RootKind::Query, &["posts"], Some("options")),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query ($options: PageQueryOptions) { posts(options: $options) { data { title } } }"
    );
}
