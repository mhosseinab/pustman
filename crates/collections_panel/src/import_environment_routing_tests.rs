//! The Import action's router: OpenAPI and Swagger files — YAML included — reach
//! the collection importer before any JSON parse, and a file matching nothing is told
//! every format the action accepts.

use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::{Keychain, Routed, route_work};
use crate::import::import_format::EXPECTED_FORMATS;

fn no_keychain() -> Keychain {
    Keychain {
        store: None,
        installed: None,
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../api_model/tests/fixtures/openapi")
        .join(name)
}

fn routes_to_collection(source: &Path) -> bool {
    let temp = TempDir::new().expect("temp dir");
    matches!(
        route_work(temp.path(), source, &no_keychain()),
        Routed::Collection
    )
}

#[test]
fn openapi_yaml_is_routed_to_the_collection_importer() {
    assert!(
        routes_to_collection(&fixture("petstore-3.1.yaml")),
        "a YAML OpenAPI document never meets the JSON-only variable-file parse"
    );
}

#[test]
fn swagger_json_is_routed_to_the_collection_importer() {
    assert!(routes_to_collection(&fixture("petstore-2.0.json")));
}

#[test]
fn unknown_file_message_names_all_formats() {
    let temp = TempDir::new().expect("temp dir");
    for (name, contents) in [
        ("other.json", r#"{"asyncapi":"2.6.0","channels":{}}"#),
        ("other.yaml", "asyncapi: 2.6.0\nchannels: {}\n"),
    ] {
        let source = temp.path().join(name);
        std::fs::write(&source, contents).expect("source writes");

        let Routed::VariableFile(Err(message)) = route_work(temp.path(), &source, &no_keychain())
        else {
            panic!("{name} is refused");
        };

        assert!(
            message.starts_with(&format!("Could not import {name}:")),
            "{message}"
        );
        assert!(message.contains(EXPECTED_FORMATS), "{message}");
        for format in [
            "Postman collection",
            "environment or globals",
            "OpenAPI 3.x",
            "Swagger 2.0",
            "JSON or YAML",
        ] {
            assert!(message.contains(format), "{format} missing: {message}");
        }
    }
}
