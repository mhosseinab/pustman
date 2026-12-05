//! Import detects the format: Postman, OpenAPI 3 and Swagger 2.0 each reach their
//! importer and then the same hardening, writes and report; anything else is refused
//! with what the sniff looked for, and an oversized file is refused before any parse.

use std::path::{Path, PathBuf};

use api_model::ImportLimits;
use tempfile::TempDir;

use super::super::{MAX_NAME_CHARS, import_work, read_bounded, too_large_message};
use super::{EXPECTED_FORMATS, ImportFormat, sniff};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../api_model/tests/fixtures/openapi")
        .join(name)
}

/// An empty workspace inside `temp`.
fn workspace(temp: &TempDir) -> PathBuf {
    let root = temp.path().join("ws");
    std::fs::create_dir_all(&root).expect("the workspace folder is created");
    std::fs::write(
        root.join("pustman.json"),
        serde_json::json!({
            "id": api_model::ItemId::new().to_string(),
            "name": "Format fixture workspace",
            "format_version": "1.0",
        })
        .to_string(),
    )
    .expect("the workspace file writes");
    root
}

#[test]
fn postman_file_still_imports_unchanged() {
    let temp = TempDir::new().expect("temp dir");
    let root = workspace(&temp);
    let source = temp.path().join("pets.postman_collection.json");
    let collection = serde_json::json!({
        "info": {
            "_postman_id": "11111111-2222-3333-4444-555555555555",
            "name": "Pets API",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [{ "name": "Get pets", "request": { "method": "GET", "url": "https://api.test/pets" } }]
    });
    std::fs::write(&source, collection.to_string()).expect("source writes");
    assert_eq!(
        sniff(collection.to_string().as_bytes()),
        Some(ImportFormat::Postman)
    );

    let outcome = import_work(&root, &source).expect("the Postman import succeeds");

    assert_eq!(outcome.collection_name, "Pets API");
    assert_eq!(
        outcome.imported.len(),
        2,
        "the collection and its request land"
    );
}

#[test]
fn openapi_yaml_imports_through_harden() {
    let temp = TempDir::new().expect("temp dir");
    let root = workspace(&temp);
    // A title past the name cap: only `harden` shortens it, so a short name proves the
    // OpenAPI result went through it.
    let title = "T".repeat(MAX_NAME_CHARS + 50);
    let yaml = format!(
        "openapi: 3.0.3\ninfo:\n  title: {title}\n  version: '1'\npaths:\n  /pets:\n    get:\n      summary: List pets\n"
    );
    let source = temp.path().join("api.yaml");
    std::fs::write(&source, &yaml).expect("source writes");
    assert_eq!(sniff(yaml.as_bytes()), Some(ImportFormat::OpenApi));

    let outcome = import_work(&root, &source).expect("the OpenAPI import succeeds");

    assert!(
        outcome.collection_name.chars().count() <= MAX_NAME_CHARS,
        "harden shortened the untrusted title: {}",
        outcome.collection_name
    );
    assert_eq!(outcome.imported.len(), 2, "{:?}", outcome.imported);
    let petstore_root = TempDir::new().expect("temp dir");
    let petstore = import_work(&workspace(&petstore_root), &fixture("petstore-3.1.yaml"))
        .expect("the petstore 3.1 YAML imports");
    assert_eq!(petstore.collection_name, "Swagger Petstore");
}

#[test]
fn swagger_json_imports_with_report() {
    let temp = TempDir::new().expect("temp dir");
    let root = workspace(&temp);
    let source = fixture("petstore-2.0.json");
    let bytes = std::fs::read(&source).expect("fixture reads");
    assert_eq!(sniff(&bytes), Some(ImportFormat::Swagger2));

    let outcome = import_work(&root, &source).expect("the Swagger 2.0 import succeeds");

    assert!(outcome.imported.len() > 1, "operations land as requests");
    let (_, importer_report) = api_model::import_swagger2(&bytes, &ImportLimits::default())
        .expect("the importer reads the fixture");
    for problem in &importer_report.problems {
        assert!(
            outcome.report.problems.contains(problem),
            "the importer's report line reaches the report board: {problem:?}"
        );
    }
}

#[test]
fn unknown_json_names_expected_formats() {
    let temp = TempDir::new().expect("temp dir");
    let root = workspace(&temp);
    let source = temp.path().join("other.json");
    std::fs::write(&source, r#"{"asyncapi":"2.6.0","channels":{}}"#).expect("source writes");

    let Err(message) = import_work(&root, &source) else {
        panic!("an unknown format is refused");
    };

    assert!(
        message.starts_with("Could not import other.json:"),
        "{message}"
    );
    assert!(message.contains(EXPECTED_FORMATS), "{message}");
}

#[test]
fn oversized_yaml_is_refused_before_parse() {
    let temp = TempDir::new().expect("temp dir");
    let source = temp.path().join("big.yaml");
    // Not valid YAML: a parse would fail with another message, so the size refusal
    // proves the parse never ran.
    let mut body = b"openapi: 3.0.0\n: : [ {\n".to_vec();
    body.resize(4096, b'x');
    std::fs::write(&source, &body).expect("source writes");
    let limits = ImportLimits {
        max_bytes: 1024,
        max_depth: 64,
    };

    let refused = read_bounded(&source, &limits).expect_err("the oversized file is refused");

    assert_eq!(refused, too_large_message(&source));
}
