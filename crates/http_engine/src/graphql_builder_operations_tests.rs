//! The builder in documents beyond one plain operation: several operations (the edit
//! lands in the first one of the path's root kind, or a new one is appended), fragments
//! (never followed), aliased fields (found by their field name) and a variable name the
//! operation already uses (the new one is numbered).

use super::*;

fn schema() -> GraphQlSchema {
    crate::graphql_schema::parse_introspection(
        br#"{"data":{"__schema":{
  "queryType":{"name":"Query"},"mutationType":{"name":"Mutation"},"subscriptionType":null,
  "types":[
    {"kind":"OBJECT","name":"Query","fields":[
      {"name":"country","args":[
        {"name":"code","type":{"kind":"NON_NULL","ofType":{"kind":"SCALAR","name":"ID"}}}],
       "type":{"kind":"OBJECT","name":"Country"}},
      {"name":"continent","args":[
        {"name":"code","type":{"kind":"NON_NULL","ofType":{"kind":"SCALAR","name":"ID"}}}],
       "type":{"kind":"OBJECT","name":"Continent"}},
      {"name":"countries","args":[],
       "type":{"kind":"LIST","ofType":{"kind":"OBJECT","name":"Country"}}}]},
    {"kind":"OBJECT","name":"Mutation","fields":[
      {"name":"renameCountry","args":[
        {"name":"name","type":{"kind":"SCALAR","name":"String"}}],
       "type":{"kind":"OBJECT","name":"Country"}}]},
    {"kind":"OBJECT","name":"Country","fields":[
      {"name":"name","args":[],"type":{"kind":"SCALAR","name":"String"}},
      {"name":"capital","args":[],"type":{"kind":"SCALAR","name":"String"}},
      {"name":"continent","args":[],"type":{"kind":"OBJECT","name":"Continent"}}]},
    {"kind":"OBJECT","name":"Continent","fields":[
      {"name":"code","args":[],"type":{"kind":"SCALAR","name":"ID"}},
      {"name":"name","args":[],"type":{"kind":"SCALAR","name":"String"}}]},
    {"kind":"SCALAR","name":"ID"},{"kind":"SCALAR","name":"String"}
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

fn query_field(fields: &[&str]) -> SelectionPath {
    path(RootKind::Query, fields, None)
}

/// Replays the recorded edits over the original text, proving they describe the change.
fn replay(original: &str, edits: &[TextEdit]) -> String {
    let mut text = original.to_string();
    for edit in edits {
        text.replace_range(edit.range.clone(), &edit.text);
    }
    text
}

#[test]
fn test_a_tick_lands_in_the_first_operation_of_its_root_kind() {
    let query =
        "query A {\n  countries {\n    name\n  }\n}\n\nquery B {\n  countries {\n    name\n  }\n}";
    let edit = toggle(
        &schema(),
        query,
        "",
        &query_field(&["countries", "capital"]),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query A {\n  countries {\n    name\n    capital\n  }\n}\n\nquery B {\n  countries {\n    name\n  }\n}",
        "the first query operation is the one the builder edits; B is left alone"
    );
    assert_eq!(replay(query, &edit.query_edits), edit.query);
}

#[test]
fn test_a_mutation_path_edits_the_mutation_even_after_a_query() {
    let query = "query A {\n  countries {\n    name\n  }\n}\n\nmutation M {\n  renameCountry {\n    name\n  }\n}";
    let edit = toggle(
        &schema(),
        query,
        "",
        &path(RootKind::Mutation, &["renameCountry", "capital"], None),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query A {\n  countries {\n    name\n  }\n}\n\nmutation M {\n  renameCountry {\n    name\n    capital\n  }\n}"
    );
}

#[test]
fn test_a_root_kind_the_document_lacks_is_appended_as_a_new_operation() {
    let query = "query A {\n  countries {\n    name\n  }\n}\n";
    let edit = toggle(
        &schema(),
        query,
        "",
        &path(RootKind::Mutation, &["renameCountry", "name"], None),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query A {\n  countries {\n    name\n  }\n}\n\nmutation {\n  renameCountry {\n    name\n  }\n}"
    );
    assert_eq!(replay(query, &edit.query_edits), edit.query);
    assert_eq!(
        selected_paths(&edit.query).expect("parses"),
        [
            path(RootKind::Query, &["countries"], None),
            path(RootKind::Query, &["countries", "name"], None),
            path(RootKind::Mutation, &["renameCountry"], None),
            path(RootKind::Mutation, &["renameCountry", "name"], None),
        ]
    );
}

#[test]
fn test_unticking_the_only_field_of_a_second_operation_removes_just_that_operation() {
    let query = "query A {\n  countries {\n    name\n  }\n}\n\nmutation M {\n  renameCountry {\n    name\n  }\n}";
    let edit = toggle(
        &schema(),
        query,
        "",
        &path(RootKind::Mutation, &["renameCountry", "name"], None),
    )
    .expect("unticks");
    assert_eq!(edit.query, "query A {\n  countries {\n    name\n  }\n}");
}

const WITH_FRAGMENT: &str = "query {\n  countries {\n    ...Names\n  }\n}\n\nfragment Names on Country {\n  name\n  continent {\n    code\n  }\n}";

#[test]
fn test_fields_selected_only_through_a_fragment_are_not_reported() {
    assert_eq!(
        selected_paths(WITH_FRAGMENT).expect("parses"),
        [query_field(&["countries"])],
        "the spread's fields are not followed into the fragment"
    );
}

#[test]
fn test_ticking_a_field_a_fragment_selects_adds_it_beside_the_spread_and_keeps_the_fragment() {
    let edit = toggle(
        &schema(),
        WITH_FRAGMENT,
        "",
        &query_field(&["countries", "name"]),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query {\n  countries {\n    ...Names\n    name\n  }\n}\n\nfragment Names on Country {\n  name\n  continent {\n    code\n  }\n}"
    );
    assert_eq!(replay(WITH_FRAGMENT, &edit.query_edits), edit.query);
}

const ALIASED: &str = "query {\n  home: country(code: \"DE\") {\n    name\n  }\n}";

#[test]
fn test_an_aliased_field_is_reported_under_its_field_name() {
    assert_eq!(
        selected_paths(ALIASED).expect("parses"),
        [
            query_field(&["country"]),
            path(RootKind::Query, &["country"], Some("code")),
            query_field(&["country", "name"]),
        ]
    );
}

#[test]
fn test_ticking_inside_an_aliased_field_keeps_its_alias() {
    let edit = toggle(
        &schema(),
        ALIASED,
        "",
        &query_field(&["country", "capital"]),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query {\n  home: country(code: \"DE\") {\n    name\n    capital\n  }\n}"
    );

    let back = toggle(
        &schema(),
        &edit.query,
        "",
        &query_field(&["country", "capital"]),
    )
    .expect("unticks");
    assert_eq!(back.query, ALIASED);
}

#[test]
fn test_ticking_an_argument_of_an_aliased_field_writes_it_after_the_field_name() {
    let query = "query {\n  home: country {\n    name\n  }\n}";
    let edit = toggle(
        &schema(),
        query,
        "",
        &path(RootKind::Query, &["country"], Some("code")),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query($code: ID!) {\n  home: country(code: $code) {\n    name\n  }\n}"
    );
}

const CODE_TAKEN: &str = "query Q($code: ID!) {\n  continent(code: $code) {\n    name\n  }\n  country {\n    name\n  }\n}";
const CODE_TAKEN_VARIABLES: &str = "{\n  \"code\": \"EU\"\n}";

#[test]
fn test_a_variable_name_already_declared_gets_a_number() {
    let edit = toggle(
        &schema(),
        CODE_TAKEN,
        CODE_TAKEN_VARIABLES,
        &path(RootKind::Query, &["country"], Some("code")),
    )
    .expect("ticks");
    assert_eq!(
        edit.query,
        "query Q($code: ID!, $code2: ID!) {\n  continent(code: $code) {\n    name\n  }\n  country(code: $code2) {\n    name\n  }\n}"
    );
    assert_eq!(
        edit.variables, "{\n  \"code\": \"EU\",\n  \"code2\": null\n}",
        "the existing value is kept and the new variable starts null"
    );
    assert_eq!(
        argument_variable(
            &edit.query,
            &path(RootKind::Query, &["country"], Some("code"))
        )
        .as_deref(),
        Some("code2")
    );
}

#[test]
fn test_unticking_a_numbered_variable_leaves_the_original_in_place() {
    let ticked = toggle(
        &schema(),
        CODE_TAKEN,
        CODE_TAKEN_VARIABLES,
        &path(RootKind::Query, &["country"], Some("code")),
    )
    .expect("ticks");
    let back = toggle(
        &schema(),
        &ticked.query,
        &ticked.variables,
        &path(RootKind::Query, &["country"], Some("code")),
    )
    .expect("unticks");
    assert_eq!(back.query, CODE_TAKEN);
    assert_eq!(back.variables, CODE_TAKEN_VARIABLES);
}
