//! A plain external delete of a known item file is reported as `ItemRemoved` carrying
//! the id the file held (REQ-COLLAB-01) — not only as the side effect of a different id
//! taking over the path, which `watcher.rs` covers.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use api_model::ItemId;
use workspace_store::{FsChange, watch};

const REQUEST_ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FD2";
const REQUEST_FILE: &str = "collections/users-api/get-user.request.json";

#[test]
fn an_external_delete_of_a_known_request_reports_item_removed_with_its_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join("pustman.json"),
        r#"{"id":"01ARZ3NDEKTSV4RRFFQ69G5FD0","name":"Delete workspace","format_version":"1.0"}"#,
    )
    .expect("write pustman.json");
    std::fs::create_dir_all(root.join("collections/users-api")).expect("mkdir");
    std::fs::write(
        root.join(REQUEST_FILE),
        format!(
            r#"{{"type":"http","id":"{REQUEST_ID}","name":"Get user","method":"GET","url":"https://api.example.test/users/1","headers":[]}}"#
        ),
    )
    .expect("write request");

    let (_watcher, rx) = watch(root).expect("watch");
    // Drain anything the fixture writes still deliver, until the tree is quiet.
    let settle_by = Instant::now() + Duration::from_secs(5);
    while Instant::now() < settle_by {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Err(RecvTimeoutError::Timeout) => break,
            Err(RecvTimeoutError::Disconnected) => panic!("the watcher stopped"),
            Ok(_) => continue,
        }
    }

    std::fs::remove_file(root.join(REQUEST_FILE)).expect("delete the request");

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(FsChange::ItemRemoved { id, path }) => {
                assert_eq!(id, ItemId::from_str(REQUEST_ID).expect("valid id"));
                assert_eq!(path, PathBuf::from(REQUEST_FILE));
                return;
            }
            Ok(other) => seen.push(other),
            Err(_) => panic!("no ItemRemoved within 2 s; saw {seen:?}"),
        }
    }
}
