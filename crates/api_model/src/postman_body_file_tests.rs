//! The import report flags body files that can point outside the workspace.

use serde_json::json;

use crate::{ImportLimits, import_collection};

fn collection_with_body(body: serde_json::Value) -> Vec<u8> {
    let collection = json!({
        "info": {
            "name": "Uploads",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [{
            "name": "Upload",
            "request": { "method": "POST", "url": "https://example.test/upload", "body": body }
        }]
    });
    serde_json::to_vec(&collection).expect("the fixture serializes")
}

fn problems(body: serde_json::Value) -> Vec<String> {
    let (_collection, report) =
        import_collection(&collection_with_body(body), &ImportLimits::default())
            .expect("the collection imports");
    report
        .problems
        .into_iter()
        .map(|problem| problem.detail)
        .collect()
}

#[test]
fn test_an_absolute_binary_body_file_is_flagged_in_the_import_report() {
    let details = problems(json!({ "mode": "file", "file": { "src": "/etc/passwd" } }));
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("outside the workspace")),
        "{details:?}"
    );
}

#[test]
fn test_a_climbing_form_data_file_is_flagged_in_the_import_report() {
    let details = problems(json!({
        "mode": "formdata",
        "formdata": [{ "key": "key", "type": "file", "src": "../../.ssh/id_ed25519" }]
    }));
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("outside the workspace")),
        "{details:?}"
    );
}

#[test]
fn test_a_relative_body_file_inside_the_workspace_is_not_flagged() {
    let details = problems(json!({ "mode": "file", "file": { "src": "data/upload.bin" } }));
    assert!(
        !details
            .iter()
            .any(|detail| detail.contains("outside the workspace")),
        "{details:?}"
    );
}
