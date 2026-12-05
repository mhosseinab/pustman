use std::path::Path;

use api_model::{MASK, SecretValues};
use smol::process::Command;
use tempfile::TempDir;

use crate::item_diff::{
    DiffBase, DiffContent, DiffLine, FieldChange, FieldValues, ItemDiff, LineTag, item_diff,
};

const REQUEST_PATH: &str = "collections/users-api/get-user.request.json";

fn git(root: &Path, arguments: &[&str]) {
    let output = smol::block_on(
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Pustman Test"])
            .args(["-c", "user.email=test@example.invalid"])
            .args(arguments)
            .output(),
    )
    .expect("git runs");
    assert!(output.status.success(), "git {arguments:?} must succeed");
}

fn git_is_installed() -> bool {
    let installed = smol::block_on(Command::new("git").arg("--version").output()).is_ok();
    if !installed {
        println!("skipped: the git binary is not installed");
    }
    installed
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("directories are created");
    }
    std::fs::write(path, contents).expect("the file is written");
}

fn request(url: &str, headers: &str, body: Option<&str>) -> String {
    let body = body.map_or(String::new(), |text| {
        format!(
            ",\n  \"body\": {{ \"mode\": \"raw\", \"language\": \"text\", \"text\": {} }}",
            serde_json::to_string(text).expect("text encodes")
        )
    });
    format!(
        "{{\n  \"type\": \"http\",\n  \"id\": \"01ARZ3NDEKTSV4RRFFQ69G5FB2\",\n  \"name\": \"Get user\",\n  \"method\": \"GET\",\n  \"url\": \"{url}\",\n  \"headers\": [{headers}]{body}\n}}\n"
    )
}

/// A repository whose HEAD holds `contents` at [`REQUEST_PATH`] (nothing when `None`).
fn repository(contents: Option<&str>) -> TempDir {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let root = directory.path();
    git(root, &["init", "-b", "main"]);
    write(root, "README.md", "workspace\n");
    if let Some(contents) = contents {
        write(root, REQUEST_PATH, contents);
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);
    directory
}

fn diff(root: &Path, secrets: &SecretValues) -> ItemDiff {
    smol::block_on(item_diff(
        root,
        Path::new(REQUEST_PATH),
        DiffBase::Head,
        secrets,
    ))
    .expect("the diff is read")
    .expect("the root is a repository")
}

fn fields(diff: &ItemDiff) -> &[FieldChange] {
    match &diff.content {
        DiffContent::Fields(fields) => fields,
        DiffContent::Raw { error, .. } => panic!("expected fields, got a raw diff: {error}"),
    }
}

fn value(old: Option<&str>, new: Option<&str>) -> FieldValues {
    FieldValues::Value {
        old: old.map(str::to_owned),
        new: new.map(str::to_owned),
    }
}

#[test]
fn url_and_header_changes_are_reported_per_field() {
    if !git_is_installed() {
        return;
    }
    let directory = repository(Some(&request(
        "https://example.invalid/users/1",
        "{ \"key\": \"Accept\", \"value\": \"text/plain\" }",
        None,
    )));
    let root = directory.path();
    write(
        root,
        REQUEST_PATH,
        &request(
            "https://example.invalid/users/2",
            "{ \"key\": \"Accept\", \"value\": \"application/json\" }, { \"key\": \"X-Trace\", \"value\": \"on\" }",
            None,
        ),
    );

    let diff = diff(root, &SecretValues::new());

    assert!(diff.has_old && diff.has_new);
    assert_eq!(
        fields(&diff),
        [
            FieldChange {
                field: "url".to_owned(),
                values: value(
                    Some("https://example.invalid/users/1"),
                    Some("https://example.invalid/users/2")
                ),
            },
            FieldChange {
                field: "header Accept".to_owned(),
                values: value(Some("text/plain"), Some("application/json")),
            },
            FieldChange {
                field: "header X-Trace".to_owned(),
                values: value(None, Some("on")),
            },
        ]
    );
}

#[test]
fn added_item_has_only_a_new_side() {
    if !git_is_installed() {
        return;
    }
    let directory = repository(None);
    let root = directory.path();
    write(
        root,
        REQUEST_PATH,
        &request("https://example.invalid/users/1", "", None),
    );

    let diff = diff(root, &SecretValues::new());

    assert!(!diff.has_old);
    assert!(diff.has_new);
    let fields = fields(&diff);
    assert!(fields.iter().any(|change| change.field == "url"));
    for change in fields {
        match &change.values {
            FieldValues::Value { old, new } => {
                assert_eq!(*old, None, "{} has no old side", change.field);
                assert!(new.is_some(), "{} has a new side", change.field);
            }
            FieldValues::Lines(lines) => assert!(
                lines.iter().all(|line| line.tag == LineTag::Inserted),
                "{} only inserts",
                change.field
            ),
        }
    }
}

#[test]
fn body_change_uses_a_line_diff() {
    if !git_is_installed() {
        return;
    }
    let directory = repository(Some(&request(
        "https://example.invalid/users",
        "",
        Some("first\nsecond\nthird\n"),
    )));
    let root = directory.path();
    write(
        root,
        REQUEST_PATH,
        &request(
            "https://example.invalid/users",
            "",
            Some("first\nchanged\nthird\n"),
        ),
    );

    let diff = diff(root, &SecretValues::new());

    let line = |tag, text: &str| DiffLine {
        tag,
        text: text.to_owned(),
    };
    assert_eq!(
        fields(&diff),
        [FieldChange {
            field: "body".to_owned(),
            values: FieldValues::Lines(vec![
                line(LineTag::Unchanged, "first"),
                line(LineTag::Deleted, "second"),
                line(LineTag::Inserted, "changed"),
                line(LineTag::Unchanged, "third"),
            ]),
        }]
    );
}

#[test]
fn secret_header_values_are_masked_in_the_diff() {
    if !git_is_installed() {
        return;
    }
    let directory = repository(Some(&request(
        "https://example.invalid/users",
        "{ \"key\": \"Authorization\", \"value\": \"Bearer token-REDACTED-old\" }",
        None,
    )));
    let root = directory.path();
    write(
        root,
        REQUEST_PATH,
        &request(
            "https://example.invalid/users",
            "{ \"key\": \"Authorization\", \"value\": \"Bearer token-REDACTED-new\" }, { \"key\": \"X-Note\", \"value\": \"uses key-REDACTED-example\" }",
            None,
        ),
    );

    let diff = diff(root, &SecretValues::from_values(["key-REDACTED-example"]));

    let rendered = format!("{diff:?}");
    for secret in [
        "token-REDACTED-old",
        "token-REDACTED-new",
        "key-REDACTED-example",
    ] {
        assert!(!rendered.contains(secret), "{secret} leaked: {rendered}");
    }
    assert_eq!(
        fields(&diff),
        [FieldChange {
            field: "header X-Note".to_owned(),
            values: value(None, Some(&format!("uses {MASK}"))),
        }],
        "a credential header whose value changed still reads as unchanged mask"
    );
}

#[test]
fn unparsable_old_side_falls_back_to_text_with_the_error() {
    if !git_is_installed() {
        return;
    }
    let directory = repository(Some("{ \"type\": \"http\", broken\n"));
    let root = directory.path();
    write(
        root,
        REQUEST_PATH,
        &request("https://example.invalid/users", "", None),
    );

    let diff = diff(root, &SecretValues::new());

    let DiffContent::Raw { lines, error } = &diff.content else {
        panic!("expected a raw fallback, got {:?}", diff.content);
    };
    assert!(error.contains("old version does not parse"), "{error}");
    assert!(
        lines
            .iter()
            .any(|line| line.tag == LineTag::Deleted && line.text.contains("broken"))
    );
    assert!(
        lines
            .iter()
            .any(|line| line.tag == LineTag::Inserted && line.text.contains("example.invalid"))
    );
}
