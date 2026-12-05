use super::*;

fn schema() -> GraphQlSchema {
    crate::graphql_schema::parse_introspection(
        br#"{"data":{"__schema":{
  "queryType":{"name":"Query"},"mutationType":null,"subscriptionType":null,
  "types":[
    {"kind":"OBJECT","name":"Query","fields":[
      {"name":"country","args":[
        {"name":"code","type":{"kind":"NON_NULL","ofType":{"kind":"SCALAR","name":"ID"}}}],
       "type":{"kind":"OBJECT","name":"Country"}},
      {"name":"countries","args":[],
       "type":{"kind":"LIST","ofType":{"kind":"OBJECT","name":"Country"}}}]},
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

fn field(fields: &[&str]) -> SelectionPath {
    SelectionPath {
        root: RootKind::Query,
        fields: fields.iter().map(|name| name.to_string()).collect(),
        argument: None,
    }
}

fn argument(fields: &[&str], argument: &str) -> SelectionPath {
    SelectionPath {
        argument: Some(argument.to_string()),
        ..field(fields)
    }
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
fn selected_paths_read_from_query() {
    let query = "query Q($c: ID!) {\n  country(code: $c) {\n    name\n    continent { code }\n  }\n  countries { capital }\n}";
    assert_eq!(
        selected_paths(query).expect("parses"),
        [
            field(&["countries"]),
            field(&["countries", "capital"]),
            field(&["country"]),
            argument(&["country"], "code"),
            field(&["country", "continent"]),
            field(&["country", "continent", "code"]),
            field(&["country", "name"]),
        ]
    );
}

#[test]
fn ticking_field_inserts_nested_selection() {
    let query = "query {\n  country(code: \"DE\") {\n    name\n  }\n}";
    let edit = toggle(
        &schema(),
        query,
        "",
        &field(&["country", "continent", "name"]),
    )
    .expect("toggles");
    assert_eq!(
        edit.query,
        "query {\n  country(code: \"DE\") {\n    name\n    continent {\n      name\n    }\n  }\n}"
    );
    assert_eq!(replay(query, &edit.query_edits), edit.query);
    assert_eq!(edit.variables, "");

    let edit = toggle(
        &schema(),
        "{ countries { name } }",
        "",
        &field(&["countries", "capital"]),
    )
    .expect("toggles inline");
    assert_eq!(edit.query, "{ countries { name capital } }");

    let edit = toggle(&schema(), "", "", &field(&["countries", "name"])).expect("starts a query");
    assert_eq!(edit.query, "query {\n  countries {\n    name\n  }\n}");
}

#[test]
fn unticking_last_child_removes_parent_selection() {
    let query =
        "query {\n  country(code: \"DE\") {\n    continent {\n      name\n    }\n    name\n  }\n}";
    let edit = toggle(
        &schema(),
        query,
        "",
        &field(&["country", "continent", "name"]),
    )
    .expect("toggles");
    assert_eq!(
        edit.query,
        "query {\n  country(code: \"DE\") {\n    name\n  }\n}"
    );
    assert_eq!(replay(query, &edit.query_edits), edit.query);

    let edit = toggle(
        &schema(),
        "{ countries { name } }",
        "",
        &field(&["countries", "name"]),
    )
    .expect("toggles the last field");
    assert_eq!(edit.query, "");
}

#[test]
fn ticking_argument_adds_operation_variable() {
    let query = "query Countries {\n  country {\n    name\n  }\n}";
    let variables = "{\n  \"limit\": 3\n}";
    let edit = toggle(&schema(), query, variables, &argument(&["country"], "code")).expect("ticks");
    assert_eq!(
        edit.query,
        "query Countries($code: ID!) {\n  country(code: $code) {\n    name\n  }\n}"
    );
    assert_eq!(edit.variables, "{\n  \"limit\": 3,\n  \"code\": null\n}");
    assert_eq!(replay(query, &edit.query_edits), edit.query);
    assert_eq!(replay(variables, &edit.variables_edits), edit.variables);

    let back = toggle(
        &schema(),
        &edit.query,
        &edit.variables,
        &argument(&["country"], "code"),
    )
    .expect("unticks");
    assert_eq!(back.query, query);
    assert_eq!(back.variables, variables);
}

#[test]
fn unparseable_query_is_never_rewritten() {
    let query = "query { country(code: \"DE\") { name ";
    assert!(matches!(
        selected_paths(query),
        Err(BuilderError::Unparseable { .. })
    ));
    assert!(matches!(
        toggle(&schema(), query, "{}", &field(&["countries", "name"])),
        Err(BuilderError::Unparseable { .. })
    ));
}

#[test]
fn placeholders_survive_edits() {
    let query = "query {\n  country(code: {{code}}) {\n    name # {{note}}\n  }\n}";
    let variables = "{\n  \"token\": {{token}}\n}";
    let edit = toggle(&schema(), query, variables, &field(&["country", "capital"]))
        .expect("ticks next to placeholders");
    assert_eq!(
        edit.query,
        "query {\n  country(code: {{code}}) {\n    name # {{note}}\n    capital\n  }\n}"
    );
    let edit = toggle(
        &schema(),
        &edit.query,
        variables,
        &argument(&["countries"], "code"),
    );
    assert!(matches!(edit, Err(BuilderError::UnknownPath { .. })));

    let edit = toggle(
        &schema(),
        "{ country(code: \"{{code}}\") { name } }",
        variables,
        &argument(&["country"], "code"),
    )
    .expect("unticks a placeholder argument");
    assert_eq!(edit.query, "{ country { name } }");
    assert_eq!(edit.variables, variables);
}
