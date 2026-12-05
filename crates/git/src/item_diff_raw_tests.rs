use std::path::Path;

use api_model::{MASK, SecretValues};
use smol::process::Command;

use crate::item_diff::{DiffBase, DiffContent, DiffLine, LineTag, item_diff};

const REQUEST_PATH: &str = "collections/api/broken.request.json";

fn git(root: &Path, arguments: &[&str]) -> bool {
    smol::block_on(
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Pustman Test"])
            .args(["-c", "user.email=test@example.invalid"])
            .args(arguments)
            .output(),
    )
    .is_ok_and(|output| output.status.success())
}

fn write(root: &Path, contents: &str) {
    let path = root.join(REQUEST_PATH);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("directories are created");
    }
    std::fs::write(path, contents).expect("the file is written");
}

/// The raw line diff between a committed `old` and a working-copy `new`, or `None` when
/// git is not installed.
fn raw_diff(old: &str, new: &str) -> Option<Vec<DiffLine>> {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let root = directory.path();
    if !git(root, &["init", "-b", "main"]) {
        println!("skipped: the git binary is not installed");
        return None;
    }
    write(root, old);
    assert!(git(root, &["add", "."]));
    assert!(git(root, &["commit", "-m", "initial"]));
    write(root, new);
    let diff = smol::block_on(item_diff(
        root,
        Path::new(REQUEST_PATH),
        DiffBase::Head,
        &SecretValues::default(),
    ))
    .expect("the diff is read")
    .expect("the root is a repository");
    match diff.content {
        DiffContent::Raw { lines, .. } => Some(lines),
        other => panic!("expected a raw fallback, got {other:?}"),
    }
}

fn texts(lines: &[DiffLine], tag: LineTag) -> Vec<&str> {
    lines
        .iter()
        .filter(|line| line.tag == tag)
        .map(|line| line.text.as_str())
        .collect()
}

#[test]
fn test_unparsable_file_never_shows_a_credential_header_value_on_either_side() {
    let old = "{ \"type\": \"http\", broken\n  \"Authorization\": \"Bearer old-token-123\",\n  \"headers\": [\n    {\n      \"key\": \"X-Api-Key\",\n      \"value\": \"old-key-456\"\n    }\n  ]\n";
    let new = "{ \"type\": \"http\", still broken\n  \"authorization\": \"Bearer new-token-789\",\n  \"headers\": [{ \"key\": \"X-Api-Key\", \"value\": \"new-key-000\" }]\n";
    let Some(lines) = raw_diff(old, new) else {
        return;
    };

    let all: String = lines
        .iter()
        .map(|line| format!("{}\n", line.text))
        .collect();
    for secret in [
        "old-token-123",
        "new-token-789",
        "old-key-456",
        "new-key-000",
    ] {
        assert!(!all.contains(secret), "{secret} leaked into:\n{all}");
    }
    let deleted = texts(&lines, LineTag::Deleted);
    let inserted = texts(&lines, LineTag::Inserted);
    let masked_authorization = format!("uthorization\": \"{MASK}\"");
    assert!(
        deleted
            .iter()
            .any(|text| text.contains(&masked_authorization)),
        "{deleted:?}"
    );
    assert!(
        inserted
            .iter()
            .any(|text| text.contains(&masked_authorization)),
        "{inserted:?}"
    );
}

#[test]
fn test_unparsable_file_whose_text_changed_shows_both_removed_and_added_lines() {
    let old = "{ broken\n  \"url\": \"https://example.invalid/old\"\n";
    let new = "{ broken\n  \"url\": \"https://example.invalid/new\"\n";
    let Some(lines) = raw_diff(old, new) else {
        return;
    };

    assert!(
        texts(&lines, LineTag::Deleted)
            .iter()
            .any(|text| text.contains("/old"))
    );
    assert!(
        texts(&lines, LineTag::Inserted)
            .iter()
            .any(|text| text.contains("/new"))
    );
    assert!(
        texts(&lines, LineTag::Unchanged)
            .iter()
            .any(|text| text.contains("broken"))
    );
}
