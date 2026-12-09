//! `Debug` of a model value names the imported `extra` fields but never prints their values.

use std::collections::BTreeMap;

use crate::{Collection, Environment, Folder, ItemId, Request, Variable, Workspace};

const SECRET: &str = "token-REDACTED-example";

fn secret_extra() -> BTreeMap<String, serde_json::Value> {
    let mut extra = BTreeMap::new();
    extra.insert(
        "currentValue".to_string(),
        serde_json::json!({ "apiKey": SECRET }),
    );
    extra
}

fn variable() -> Variable {
    serde_json::from_value(serde_json::json!({
        "key": "base",
        "value": "https://example.test",
        "currentValue": { "apiKey": SECRET },
    }))
    .unwrap()
}

fn assert_hides_secret(debug: String) {
    assert!(
        !debug.contains(SECRET),
        "a secret leaked through Debug: {debug}"
    );
    assert!(
        debug.contains("currentValue"),
        "Debug still names the extra field: {debug}"
    );
}

#[test]
fn test_variable_debug_names_extra_fields_without_their_values() {
    assert_hides_secret(format!("{:?}", variable()));
}

#[test]
fn test_environment_debug_never_prints_an_extra_value() {
    let environment = Environment {
        id: ItemId::new(),
        name: "staging".to_string(),
        variables: vec![variable()],
        extra: secret_extra(),
    };
    assert_hides_secret(format!("{environment:?}"));
}

#[test]
fn test_workspace_collection_and_folder_debug_never_print_an_extra_value() {
    let workspace = Workspace {
        id: ItemId::new(),
        name: "team".to_string(),
        format_version: "1.0".to_string(),
        extra: secret_extra(),
    };
    assert_hides_secret(format!("{workspace:?}"));

    let folder = Folder {
        id: ItemId::new(),
        name: "users".to_string(),
        description: None,
        auth: Default::default(),
        children: Vec::new(),
        order: Vec::new(),
        extra: secret_extra(),
    };
    assert_hides_secret(format!("{folder:?}"));

    let collection = Collection {
        id: ItemId::new(),
        name: "api".to_string(),
        description: None,
        auth: Default::default(),
        variables: vec![variable()],
        order: Vec::new(),
        children: vec![folder.into()],
        extra: secret_extra(),
    };
    assert_hides_secret(format!("{collection:?}"));
}

#[test]
fn test_unsupported_request_debug_prints_its_tag_and_keys_only() {
    let request = Request::Unsupported(serde_json::json!({
        "type": "mqtt",
        "name": "telemetry",
        "currentValue": { "password": SECRET },
    }));
    let debug = format!("{request:?}");
    assert_hides_secret(debug.clone());
    assert!(debug.contains("mqtt"), "Debug names the raw kind: {debug}");
}
