use prost_reflect::{DescriptorPool, MessageDescriptor};

use super::*;

const PROTO: &str = r#"
syntax = "proto3";
package orders.v1;

import "google/protobuf/timestamp.proto";

enum OrderStatus {
  PENDING = 0;
  PROCESSING = 1;
  SHIPPED = 2;
}

message OrderFilter {
  string customer_id = 1;
  google.protobuf.Timestamp created_after = 2;
}

message ListOrdersRequest {
  optional OrderStatus status = 1;
  int32 page_size = 2;
  repeated string page_token = 3;
  OrderFilter filter = 4;
  map<string, OrderFilter> named = 5;
  oneof contact {
    string email = 6;
  }
}

message Node {
  string label = 1;
  Node child = 2;
  repeated Node children = 3;
}
"#;

fn message(name: &str) -> MessageDescriptor {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("orders.proto");
    std::fs::write(&path, PROTO).expect("write proto");
    let mut compiler = protox::Compiler::new([directory.path()]).expect("compiler");
    compiler.include_imports(true);
    compiler.open_files([&path]).expect("proto compiles");
    let pool: DescriptorPool = compiler.descriptor_pool();
    pool.get_message_by_name(name).expect("message exists")
}

fn field<'a>(fields: &'a [FieldShape], name: &str) -> &'a FieldShape {
    fields
        .iter()
        .find(|field| field.name == name)
        .unwrap_or_else(|| panic!("field {name} is listed"))
}

#[test]
fn shape_lists_fields_with_numbers_and_labels() {
    let shape = message_shape(&message("orders.v1.ListOrdersRequest"));

    assert_eq!(shape.full_name, "orders.v1.ListOrdersRequest");
    let rows: Vec<(&str, &str, u32, &str)> = shape
        .fields
        .iter()
        .map(|field| {
            (
                field.name.as_str(),
                field.type_name.as_str(),
                field.number,
                field.label.as_str(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("status", "OrderStatus", 1, "optional"),
            ("page_size", "int32", 2, ""),
            ("page_token", "string", 3, "repeated"),
            ("filter", "OrderFilter", 4, ""),
            ("named", "map<string, OrderFilter>", 5, "map"),
            ("email", "string", 6, "oneof contact"),
        ]
    );

    let status = field(&shape.fields, "status");
    assert_eq!(
        status.field_type,
        FieldType::Enum {
            full_name: String::from("orders.v1.OrderStatus"),
            values: vec![
                (String::from("PENDING"), 0),
                (String::from("PROCESSING"), 1),
                (String::from("SHIPPED"), 2),
            ],
        }
    );

    let filter = field(&shape.fields, "filter");
    assert_eq!(
        filter.field_type,
        FieldType::Message(String::from("orders.v1.OrderFilter"))
    );
    let filter_message = filter.expands_to.clone().expect("a message field expands");
    let ancestors = [
        shape.full_name.clone(),
        filter_message.full_name().to_string(),
    ];
    let filter_children = field_children(&filter_message, &ancestors);
    let created_after = field(&filter_children, "created_after");
    assert_eq!(created_after.type_name, "google.protobuf.Timestamp");
    assert!(
        created_after.expands_to.is_none(),
        "well-known types are not expanded"
    );
    let named = field(&shape.fields, "named")
        .expands_to
        .clone()
        .expect("a map expands to its value message");
    assert_eq!(
        field_children(&named, &ancestors).len(),
        2,
        "a map lists its value message's fields"
    );
}

#[test]
fn recursive_message_does_not_loop() {
    let shape = message_shape(&message("orders.v1.Node"));

    let child = field(&shape.fields, "child");
    assert_eq!(
        child.stop,
        Some(Stop::Recursive),
        "a self reference is flagged"
    );
    assert!(
        child.expands_to.is_none(),
        "a self reference is not expanded"
    );
    let children = field(&shape.fields, "children");
    assert_eq!(children.stop, Some(Stop::Recursive));
    assert_eq!(children.label, "repeated");
}
