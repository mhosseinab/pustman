//! A type page labels each kind of member: an interface's possible types are not
//! listed as its fields.

use std::sync::Arc;

use gpui::{AppContext, TestAppContext};
use ui::test_support::init_test;

use super::{DocsRow, GraphQlDocs};

const SCHEMA: &str = r#"{"data":{"__schema":{
  "queryType":{"name":"Query"},
  "types":[
    {"kind":"OBJECT","name":"Query","fields":[
      {"name":"node","args":[],"type":{"kind":"INTERFACE","name":"Node"},"isDeprecated":false}
    ]},
    {"kind":"INTERFACE","name":"Node","fields":[
      {"name":"id","args":[],"type":{"kind":"SCALAR","name":"ID"},"isDeprecated":false}
    ],"possibleTypes":[{"kind":"OBJECT","name":"User"}]},
    {"kind":"OBJECT","name":"User","fields":[
      {"name":"id","args":[],"type":{"kind":"SCALAR","name":"ID"},"isDeprecated":false}
    ],"interfaces":[{"kind":"INTERFACE","name":"Node"}]},
    {"kind":"SCALAR","name":"ID"}
  ]}}}"#;

#[gpui::test]
fn test_an_interface_page_heads_its_fields_and_possible_types_apart(cx: &mut TestAppContext) {
    cx.update(init_test);
    let schema = http_engine::graphql_schema::parse_introspection(SCHEMA.as_bytes())
        .expect("the fixture schema parses");
    let docs = cx.new(GraphQlDocs::new);
    let labels = docs.update(cx, |docs, cx| {
        docs.set_schema(Some(Arc::new(schema)), cx);
        docs.open_type("Node", cx);
        docs.rows().iter().map(DocsRow::label).collect::<Vec<_>>()
    });
    assert_eq!(labels, ["FIELDS", "id: ID", "POSSIBLE TYPES", "User: User"]);
}
