//! Files saved before each kind had its own suffix: a GraphQL request kept in a legacy
//! `.request.json` moves to `.graphql.json` on its next save, and a request of a known
//! kind that no longer decodes keeps the suffix it was read from.

use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use api_model::{ItemId, Request};
use tempfile::TempDir;

use super::suffix_for;
use crate::{Item, ItemBody, open, save_item};

const WORKSPACE_ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

fn write_workspace(root: &Path) {
    fs::write(
        root.join("pustman.json"),
        format!(
            "{{\n  \"id\": \"{WORKSPACE_ID}\",\n  \"name\": \"Legacy\",\n  \"format_version\": \"1.0\"\n}}\n"
        ),
    )
    .unwrap_or_else(|error| panic!("write pustman.json: {error}"));
}

#[test]
fn a_legacy_graphql_request_file_moves_to_its_own_suffix_on_save() {
    let scratch = TempDir::new().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let root = scratch.path();
    write_workspace(root);
    let id = "01ARZ3NDEKTSV4RRFFQ69G5FC1";
    let legacy = PathBuf::from("collections/users-api/search.request.json");
    fs::create_dir_all(root.join("collections/users-api"))
        .unwrap_or_else(|error| panic!("create dir: {error}"));
    fs::write(
        root.join(&legacy),
        serde_json::json!({
            "type": "graphql", "id": id, "name": "Search",
            "url": "https://api.example.test/graphql", "query": "{ users { id } }"
        })
        .to_string(),
    )
    .unwrap_or_else(|error| panic!("write legacy file: {error}"));

    let snapshot = open(root).unwrap_or_else(|error| panic!("open: {error}"));
    let item_id = ItemId::from_str(id).unwrap_or_else(|error| panic!("id: {error:?}"));
    let item = snapshot
        .items
        .get(&item_id)
        .unwrap_or_else(|| panic!("the legacy file loads: {:?}", snapshot.problems))
        .clone();
    assert_eq!(item.path.as_deref(), Some(legacy.as_path()));

    let saved = save_item(root, &item).unwrap_or_else(|error| panic!("save: {error}"));

    assert_eq!(
        saved,
        PathBuf::from("collections/users-api/search.graphql.json")
    );
    assert!(!root.join(&legacy).exists(), "the legacy file is gone");
    let reopened = open(root).unwrap_or_else(|error| panic!("reopen: {error}"));
    assert!(reopened.problems.is_empty(), "{:?}", reopened.problems);
    assert_eq!(
        reopened
            .items
            .get(&item_id)
            .and_then(|item| item.path.clone()),
        Some(saved)
    );
}

#[test]
fn an_unsupported_request_of_a_known_kind_keeps_its_suffix() {
    // A gRPC request whose fields this build cannot decode is kept raw.
    let raw = serde_json::json!({
        "type": "grpc", "id": "01ARZ3NDEKTSV4RRFFQ69G5FC2", "name": "Greeter",
        "target": 42
    });
    let request = Request::Unsupported(raw);
    assert_eq!(suffix_for(&request), ".grpc.json");

    let scratch = TempDir::new().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let saved = save_item(
        scratch.path(),
        &Item {
            body: ItemBody::Request(request),
            dir: PathBuf::from("collections/users-api"),
            path: Some(PathBuf::from("collections/users-api/greeter.grpc.json")),
        },
    )
    .unwrap_or_else(|error| panic!("save: {error}"));

    assert_eq!(
        saved,
        PathBuf::from("collections/users-api/greeter.grpc.json"),
        "the raw request stays in the file it was read from"
    );
}

#[test]
fn an_unsupported_request_of_an_unknown_kind_lives_in_a_request_file() {
    let request = Request::Unsupported(serde_json::json!({
        "type": "mqtt", "id": "01ARZ3NDEKTSV4RRFFQ69G5FC3", "name": "Broker"
    }));

    assert_eq!(suffix_for(&request), ".request.json");
}
