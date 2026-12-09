//! A definition row's tooltip names the whole type and why expansion stopped.

use grpc_client::message_shape::{MAX_DEPTH, Stop};

use super::type_tooltip;

#[test]
fn test_a_depth_limited_type_explains_the_cap() {
    let tooltip = type_tooltip("Node", Some(Stop::DepthLimit));
    assert!(tooltip.starts_with("Node"), "{tooltip}");
    assert!(
        tooltip.contains(&format!("{MAX_DEPTH} levels")),
        "{tooltip}"
    );
}

#[test]
fn test_a_long_type_name_is_shown_whole() {
    let name = "very.long.package.name.SomeDeeplyNestedMessageType";
    assert_eq!(type_tooltip(name, None), name);
}

#[test]
fn test_a_recursive_type_says_it_contains_itself() {
    assert!(type_tooltip("Tree", Some(Stop::Recursive)).contains("contains itself"));
}
