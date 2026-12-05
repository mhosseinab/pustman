use super::*;

fn schema() -> GraphQlSchema {
    crate::graphql_schema::parse_introspection(
        br#"{"data":{"__schema":{
  "queryType":{"name":"Query"},"mutationType":null,"subscriptionType":null,
  "types":[
    {"kind":"OBJECT","name":"Query","fields":[
      {"name":"country","description":"One country by code.","args":[
        {"name":"code","type":{"kind":"NON_NULL","ofType":{"kind":"SCALAR","name":"ID"}}}],
       "type":{"kind":"OBJECT","name":"Country"}},
      {"name":"countries","args":[
        {"name":"continent","description":"Filter by continent.","type":{"kind":"ENUM","name":"Continent"}}],
       "type":{"kind":"NON_NULL","ofType":{"kind":"LIST","ofType":{"kind":"OBJECT","name":"Country"}}}}]},
    {"kind":"OBJECT","name":"Country","description":"A country.","fields":[
      {"name":"name","description":"The English name.","args":[],"type":{"kind":"NON_NULL","ofType":{"kind":"SCALAR","name":"String"}}},
      {"name":"capital","args":[],"type":{"kind":"SCALAR","name":"String"}}]},
    {"kind":"ENUM","name":"Continent","enumValues":[
      {"name":"EUROPE","description":"Europe."},{"name":"ASIA"}]},
    {"kind":"SCALAR","name":"ID"},{"kind":"SCALAR","name":"String"}
  ]}}}"#,
    )
    .expect("fixture schema parses")
}

/// The completion labels at the `|` marker.
fn labels(document: &str) -> Vec<String> {
    let cursor = document.find('|').expect("cursor marker");
    let text = document.replace('|', "");
    completions(&schema(), &text, cursor)
        .items
        .into_iter()
        .map(|item| item.label)
        .collect()
}

#[test]
fn completes_root_query_fields() {
    assert_eq!(labels("{ |"), ["country", "countries"]);
    assert_eq!(labels("query Q { coun| }"), ["country", "countries"]);
    let result = completions(&schema(), "{ coun", 6);
    assert_eq!(result.replace, 2..6);
    assert_eq!(result.items[0].detail.as_deref(), Some("Country"));
}

#[test]
fn completes_nested_fields_by_parent_type() {
    assert_eq!(labels("{ countries { na| } }"), ["name"]);
    assert_eq!(
        labels("{ c: country(code: \"DE\") { name | } }"),
        ["name", "capital"]
    );
}

#[test]
fn completes_arguments_and_enum_values() {
    assert_eq!(labels("{ countries(|) }"), ["continent"]);
    assert_eq!(labels("{ countries(continent: |) }"), ["EUROPE", "ASIA"]);
    assert_eq!(labels("{ countries(continent: E|"), ["EUROPE"]);
    assert_eq!(labels("fragment F on Cou|"), ["Country"]);
}

#[test]
fn hover_returns_field_description_and_type() {
    let document = "{ countries { name } }";
    let at = document.find("name").expect("name") + 1;
    let hover = hover(&schema(), document, at).expect("hover");
    assert_eq!(hover.contents, "name: String!\n\nThe English name.");
    assert_eq!(hover.range, 14..18);
}

#[test]
fn unknown_field_reports_line_and_column() {
    let diagnostics = validate(&schema(), "{\n  countries {\n    population\n  }\n}");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!((diagnostics[0].line, diagnostics[0].column), (3, 5));
    assert!(diagnostics[0].message.contains("population"));
    let wrong_enum = validate(&schema(), "{ countries(continent: MARS) { name } }");
    assert!(wrong_enum[0].message.contains("MARS"));
    let unknown_argument = validate(&schema(), "{ countries(size: 1) { name } }");
    assert!(unknown_argument[0].message.contains("size"));
}

#[test]
fn missing_required_argument_is_reported() {
    let diagnostics = validate(&schema(), "{ country { name } }");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!((diagnostics[0].line, diagnostics[0].column), (1, 3));
    assert!(diagnostics[0].message.contains("\"code\""));
    assert!(validate(&schema(), "{ country(code: \"DE\") { name } }").is_empty());
}

#[test]
fn incomplete_document_still_completes() {
    assert_eq!(
        labels("query Q($c: ID!) {\n  country(code: $c) {\n    |"),
        ["name", "capital"]
    );
    assert_eq!(labels("# { ignored\n{ countries { |"), ["name", "capital"]);
}
