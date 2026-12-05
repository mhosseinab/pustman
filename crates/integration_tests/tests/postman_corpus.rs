//! The import exit criterion: at least 99% of the requests in a corpus of real public
//! Postman v2.1 collections (`fixtures/postman_corpus/`, sources and licences in its
//! `README.md`) import as HTTP requests, and every miss is itemised.
//!
//! The expected count comes from walking each file's raw `item` arrays, never from the
//! importer, so a request the importer drops or mis-types shows up as a miss.

#![allow(clippy::expect_used)]

use std::path::Path;

use api_model::{Child, ImportLimits, Request};
use serde_json::Value;

const REQUIRED_PERCENT: f64 = 99.0;

fn corpus() -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/postman_corpus");
    let mut collections: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .expect("the corpus directory reads")
        .map(|entry| entry.expect("a corpus entry reads").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .map(|path| {
            let name = path
                .file_name()
                .expect("a corpus file has a name")
                .to_string_lossy()
                .into_owned();
            (name, std::fs::read(&path).expect("a corpus file reads"))
        })
        .collect();
    collections.sort();
    collections
}

/// Request paths and names in the raw JSON: an item with an `item` array is a folder, any
/// other item is a request (the v2.1 schema's `item` definition).
fn raw_requests(items: &[Value], path: &str, out: &mut Vec<String>) {
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        match item.get("item").and_then(Value::as_array) {
            Some(children) => raw_requests(children, &format!("{item_path}.item"), out),
            None => {
                let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                out.push(format!("{item_path} {name:?}"));
            }
        }
    }
}

/// Requests the importer produced that are sent over HTTP (plain HTTP and GraphQL-over-HTTP).
fn imported_http_requests(children: &[Child]) -> usize {
    children
        .iter()
        .map(|child| match child {
            Child::Folder(folder) => imported_http_requests(&folder.children),
            Child::Request(Request::Http(_) | Request::GraphQl(_)) => 1,
            Child::Request(_) => 0,
        })
        .sum()
}

#[test]
fn postman_corpus_imports_at_least_99_percent() {
    let collections = corpus();
    assert!(
        collections.len() >= 30,
        "the corpus holds about thirty collections, found {}",
        collections.len()
    );

    let mut expected_total = 0usize;
    let mut imported_total = 0usize;
    let mut misses: Vec<String> = Vec::new();
    for (name, bytes) in &collections {
        let raw: Value = serde_json::from_slice(bytes).expect("a corpus file is JSON");
        let mut expected = Vec::new();
        if let Some(items) = raw.get("item").and_then(Value::as_array) {
            raw_requests(items, "item", &mut expected);
        }
        let imported = match api_model::import_collection(bytes, &ImportLimits::default()) {
            Ok((collection, _report)) => imported_http_requests(&collection.children),
            Err(error) => {
                misses.push(format!("{name}: import refused the file: {error:?}"));
                0
            }
        };
        println!("{name}: {imported}/{} requests imported", expected.len());
        if imported < expected.len() {
            misses.push(format!(
                "{name}: {} of {} requests missing; raw requests: {}",
                expected.len() - imported,
                expected.len(),
                expected.join(", ")
            ));
        }
        expected_total += expected.len();
        imported_total += imported.min(expected.len());
    }

    assert!(expected_total > 0, "the corpus holds requests");
    let percent = imported_total as f64 * 100.0 / expected_total as f64;
    println!("corpus: {imported_total}/{expected_total} requests imported ({percent:.2}%)");
    for miss in &misses {
        println!("miss: {miss}");
    }
    assert!(
        percent >= REQUIRED_PERCENT,
        "{percent:.2}% of corpus requests imported, below {REQUIRED_PERCENT}%; misses:\n{}",
        misses.join("\n")
    );
}
