use prost_reflect::{DescriptorPool, MessageDescriptor};

use super::*;

const PROTO: &str = r#"
syntax = "proto3";
package shop;

import "google/protobuf/timestamp.proto";

enum Color {
  COLOR_RED = 0;
  COLOR_BLUE = 1;
}

message Item {
  string name = 1;
  int32 count = 2;
  Color color = 3;
}

message Order {
  string id = 1;
  int64 total_cents = 2;
  double weight = 3;
  bool gift = 4;
  bytes note = 5;
  Item primary = 6;
  repeated Item items = 7;
  map<string, int32> tags = 8;
  google.protobuf.Timestamp placed_at = 9;
  oneof contact {
    string email = 10;
    string phone = 11;
  }
}

message Node {
  string label = 1;
  Node child = 2;
  repeated Node children = 3;
}
"#;

fn pool() -> DescriptorPool {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("shop.proto");
    std::fs::write(&path, PROTO).expect("write proto");
    let mut compiler = protox::Compiler::new([directory.path()]).expect("compiler");
    compiler.include_imports(true);
    compiler.open_files([&path]).expect("proto compiles");
    compiler.descriptor_pool()
}

fn message(name: &str) -> MessageDescriptor {
    pool().get_message_by_name(name).expect("message exists")
}

#[test]
fn example_message_parses_back() {
    let order = message("shop.Order");
    let json = example(&order);

    let parsed = parse(&json, &order).expect("example parses");
    let value: serde_json::Value = serde_json::from_str(&json).expect("example is JSON");
    for key in [
        "id",
        "totalCents",
        "weight",
        "gift",
        "note",
        "primary",
        "items",
        "tags",
        "placedAt",
        "email",
    ] {
        assert!(value.get(key).is_some(), "example sets {key}: {json}");
    }
    assert!(value.get("phone").is_none(), "only one oneof member is set");
    assert_eq!(value["primary"]["color"], "COLOR_RED");
    let round_trip: serde_json::Value =
        serde_json::from_str(&to_json(&parsed)).expect("to_json is JSON");
    assert_eq!(round_trip["primary"]["name"], value["primary"]["name"]);
}

#[test]
fn unknown_field_error_names_path() {
    let order = message("shop.Order");
    let error = parse(
        r#"{"primary": {"name": "a", "colour": "COLOR_RED"}}"#,
        &order,
    )
    .expect_err("unknown field rejected");

    assert_eq!(error.path, "primary.colour");
}

#[test]
fn wrong_type_error_names_nested_path() {
    let order = message("shop.Order");
    let error = parse(r#"{"items": [{"name": "a"}, {"count": "many"}]}"#, &order)
        .expect_err("wrong type rejected");

    assert_eq!(error.path, "items[1].count");
    assert!(!error.reason.is_empty());
}

#[test]
fn recursive_message_example_terminates() {
    let node = message("shop.Node");
    let json = example(&node);

    parse(&json, &node).expect("recursive example parses");
    let value: serde_json::Value = serde_json::from_str(&json).expect("JSON");
    let mut depth = 0;
    let mut current = &value;
    while let Some(child) = current.get("child") {
        depth += 1;
        current = child;
    }
    assert_eq!(depth, 3, "recursion stops at depth 3: {json}");
}
