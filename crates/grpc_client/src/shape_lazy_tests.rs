//! `message_shape` builds one level at a time and flags where expansion stops.

use prost_reflect::{DescriptorPool, MessageDescriptor};

use crate::message_shape::{FieldShape, MAX_DEPTH, Stop, field_children, message_shape};

const PROTO: &str = r#"
syntax = "proto3";
package shapes.v1;

message Leaf { string a = 1; string b = 2; string c = 3; string d = 4; }
message Mid { Leaf l1 = 1; Leaf l2 = 2; Leaf l3 = 3; Leaf l4 = 4; }
message Fan { Mid m1 = 1; Mid m2 = 2; Mid m3 = 3; Mid m4 = 4; }

message A { string name = 1; B b = 2; }
message B { A a = 1; }

message L1 { L2 next = 1; }
message L2 { L3 next = 1; }
message L3 { L4 next = 1; }
message L4 { L5 next = 1; }
message L5 { L6 next = 1; }
message L6 { L7 next = 1; }
message L7 { L8 next = 1; }
message L8 { L9 next = 1; }
message L9 { L10 next = 1; }
message L10 { string end = 1; }
"#;

fn pool() -> DescriptorPool {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("shapes.proto");
    std::fs::write(&path, PROTO).expect("write proto");
    let mut compiler = protox::Compiler::new([directory.path()]).expect("compiler");
    compiler.open_files([&path]).expect("proto compiles");
    compiler.descriptor_pool()
}

fn message(pool: &DescriptorPool, name: &str) -> MessageDescriptor {
    pool.get_message_by_name(name).expect("message exists")
}

fn only(fields: &[FieldShape], name: &str) -> FieldShape {
    fields
        .iter()
        .find(|field| field.name == name)
        .cloned()
        .unwrap_or_else(|| panic!("field {name} is listed"))
}

#[test]
fn fan_out_shape_builds_one_level_until_expanded() {
    let pool = pool();
    let shape = message_shape(&message(&pool, "shapes.v1.Fan"));
    assert_eq!(shape.fields.len(), 4, "only the top level is built");
    let m1 = only(&shape.fields, "m1");
    let mid = m1.expands_to.expect("a message field is expandable");
    let level_two = field_children(
        &mid,
        &[shape.full_name.clone(), mid.full_name().to_string()],
    );
    assert_eq!(
        level_two.len(),
        4,
        "expanding builds exactly one more level"
    );
}

#[test]
fn mutual_recursion_is_flagged_on_the_way_back() {
    let pool = pool();
    let shape = message_shape(&message(&pool, "shapes.v1.A"));
    let b = only(&shape.fields, "b");
    assert_eq!(b.stop, None);
    let b_message = b.expands_to.expect("B expands");
    let children = field_children(
        &b_message,
        &[shape.full_name.clone(), b_message.full_name().to_string()],
    );
    let a = only(&children, "a");
    assert_eq!(a.stop, Some(Stop::Recursive));
    assert!(a.expands_to.is_none());
}

#[test]
fn deep_chain_is_flagged_at_the_depth_limit() {
    let pool = pool();
    let root = message(&pool, "shapes.v1.L1");
    let mut ancestors = vec![root.full_name().to_string()];
    let mut fields = message_shape(&root).fields;
    while let Some(next) = only(&fields, "next").expands_to {
        ancestors.push(next.full_name().to_string());
        fields = field_children(&next, &ancestors);
    }
    assert_eq!(ancestors.len(), MAX_DEPTH);
    assert_eq!(only(&fields, "next").stop, Some(Stop::DepthLimit));
}
