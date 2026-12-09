//! Field-level differences of one workspace item between git and the working tree
//! (REQ-COLLAB-04): what a reviewer reads before committing a request.
//!
//! Both sides are parsed as items and compared per field — method, URL, params, headers,
//! body, auth kind and the preserved scripts — so a reordered JSON key never shows up as a
//! change. Every value shown passes through `api_model`'s redaction (D8) first: a diff is a
//! display surface, and a credential header must never reach it in the clear.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use api_model::{
    HttpRequest, KeyValue, MASK, Request, SecretValues, redact_headers, redact_text, redact_url,
};
use similar::{ChangeTag, TextDiff};

use crate::status::{GitError, git_command};

/// What `git` answers when `root` is not inside a repository, on the `LC_ALL=C` message.
const NOT_A_REPOSITORY: &str = "not a git repository";

/// The `LC_ALL=C` messages of `git show <rev>:<path>` when the old side has no such file
/// (a new item) or there is no commit yet: the old side is absent, not an error.
const ABSENT_OLD_SIDE: [&str; 4] = [
    "does not exist",
    "exists on disk, but not in",
    "invalid object name",
    "bad revision",
];

/// The `extra` key Postman scripts are preserved under (REQ-MODEL-02).
const SCRIPTS_KEY: &str = "event";

/// Which committed state the working tree is compared against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffBase {
    /// The last commit.
    Head,
    /// The staged version.
    Index,
}

/// One line of a line diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: LineTag,
    /// The line's text without its line ending.
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineTag {
    Unchanged,
    Deleted,
    Inserted,
}

/// How one field changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldValues {
    /// A short value: `None` on the side where the field is absent.
    Value {
        old: Option<String>,
        new: Option<String>,
    },
    /// Free text (the body, the scripts), as a line diff.
    Lines(Vec<DiffLine>),
}

/// One changed field. `field` names it as the panel shows it: `method`, `url`, `name`,
/// `param <key>`, `path variable <key>`, `header <name>`, `body`, `auth`, `scripts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldChange {
    pub field: String,
    pub values: FieldValues,
}

/// What the diff holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffContent {
    /// Both present sides parsed: the fields that differ.
    Fields(Vec<FieldChange>),
    /// A side did not parse as an item: the (redacted) file text as a line diff, and
    /// why the parse failed.
    Raw { lines: Vec<DiffLine>, error: String },
}

/// The differences of one item file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemDiff {
    /// The file, relative to the workspace root.
    pub path: PathBuf,
    /// Whether the base (HEAD or the index) holds the file.
    pub has_old: bool,
    /// Whether the working tree holds the file.
    pub has_new: bool,
    pub content: DiffContent,
}

/// The field-level diff of the item at `path` (relative to the workspace `root`) between
/// `base` and the working tree. Values in `secrets` are masked wherever they appear, and
/// credential headers are masked whatever they hold. `Ok(None)` when `root` is not in a
/// repository or `git` is absent, the same as [`crate::changes`].
///
/// # Errors
///
/// [`GitError::Run`] when `git` fails for another reason or the working-tree file cannot
/// be read.
pub async fn item_diff(
    root: &Path,
    path: &Path,
    base: DiffBase,
    secrets: &SecretValues,
) -> Result<Option<ItemDiff>, GitError> {
    let Some(old) = old_side(root, path, base).await? else {
        return Ok(None);
    };
    // A working copy too large to diff is not read at all; its size says enough.
    if let Ok(metadata) = smol::fs::metadata(root.join(path)).await
        && metadata.len() > MAX_DIFF_BYTES as u64
    {
        return Ok(Some(skipped(
            path.to_path_buf(),
            old.is_some(),
            true,
            too_large_reason(),
        )));
    }
    let new = match smol::fs::read(root.join(path)).await {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            return Err(GitError::Run {
                reason: format!("cannot read {}: {error}", path.display()),
            });
        }
    };
    Ok(Some(diff_sides(
        path.to_path_buf(),
        old.as_deref(),
        new.as_deref(),
        secrets,
    )))
}

/// The file's bytes at `base`: `Ok(None)` without a repository, `Ok(Some(None))` when the
/// base has no such file.
async fn old_side(
    root: &Path,
    path: &Path,
    base: DiffBase,
) -> Result<Option<Option<Vec<u8>>>, GitError> {
    let revision = match base {
        DiffBase::Head => "HEAD",
        DiffBase::Index => "",
    };
    // `./` makes the path relative to `-C root`, which is the workspace, wherever the
    // repository's top level is.
    let object = format!("{revision}:./{}", path.display());
    let mut command = git_command(root, std::env::vars_os());
    command.args(["show", &object]);
    let output = match command.output().await {
        Ok(output) => output,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(GitError::Run {
                reason: error.to_string(),
            });
        }
    };
    if output.status.success() {
        return Ok(Some(Some(output.stdout)));
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.contains(NOT_A_REPOSITORY) {
        return Ok(None);
    }
    if ABSENT_OLD_SIDE
        .iter()
        .any(|message| stderr.contains(message))
    {
        return Ok(Some(None));
    }
    let reason = if stderr.is_empty() {
        format!("git show {object} failed with {}", output.status)
    } else {
        stderr
    };
    Err(GitError::Run { reason })
}

/// The largest side the diff reads: item files are a few kilobytes, and the text diff
/// grows with the product of both sides' lengths.
const MAX_DIFF_BYTES: usize = 1024 * 1024;

fn too_large_reason() -> String {
    format!(
        "the file is larger than {} MB",
        MAX_DIFF_BYTES / (1024 * 1024)
    )
}

/// An item diff that shows no lines, only why: a side too large or binary.
fn skipped(path: PathBuf, has_old: bool, has_new: bool, reason: String) -> ItemDiff {
    ItemDiff {
        path,
        has_old,
        has_new,
        content: DiffContent::Raw {
            lines: Vec::new(),
            error: reason,
        },
    }
}

/// Why a side cannot be diffed as text, if it cannot: over [`MAX_DIFF_BYTES`], or binary
/// (a NUL byte, git's own test), which a lossy UTF-8 text diff would only garble.
fn undiffable(old: Option<&[u8]>, new: Option<&[u8]>) -> Option<String> {
    let sides = [old, new];
    let sides = sides.iter().flatten();
    if sides.clone().any(|bytes| bytes.len() > MAX_DIFF_BYTES) {
        Some(too_large_reason())
    } else if sides.clone().any(|bytes| bytes.contains(&0)) {
        Some("the file is binary".to_owned())
    } else {
        None
    }
}

fn diff_sides(
    path: PathBuf,
    old: Option<&[u8]>,
    new: Option<&[u8]>,
    secrets: &SecretValues,
) -> ItemDiff {
    if let Some(reason) = undiffable(old, new) {
        return skipped(path, old.is_some(), new.is_some(), reason);
    }
    let parsed_old = old.map(serde_json::from_slice::<Request>).transpose();
    let parsed_new = new.map(serde_json::from_slice::<Request>).transpose();
    let content = match (parsed_old, parsed_new) {
        (Ok(old_request), Ok(new_request)) => DiffContent::Fields(request_changes(
            old_request.as_ref(),
            new_request.as_ref(),
            secrets,
        )),
        (old_result, new_result) => {
            let mut errors = Vec::new();
            if let Err(error) = old_result {
                errors.push(format!("old version does not parse: {error}"));
            }
            if let Err(error) = new_result {
                errors.push(format!("working copy does not parse: {error}"));
            }
            let text = |bytes: Option<&[u8]>| {
                mask_raw_credentials(
                    &redact_text(&String::from_utf8_lossy(bytes.unwrap_or_default()), secrets),
                    secrets,
                )
            };
            DiffContent::Raw {
                lines: line_diff(&text(old), &text(new)),
                // serde's message can quote the offending value.
                error: redact_text(&errors.join("; "), secrets),
            }
        }
    };
    ItemDiff {
        path,
        has_old: old.is_some(),
        has_new: new.is_some(),
        content,
    }
}

/// Mask credential values in text that did not parse, line by line: a JSON member whose
/// key is a credential header (`"Authorization": "Bearer …"`), and the `"value"` member
/// of a `{"key": "Authorization", "value": …}` row, which may sit on a later line. Which
/// names are credentials is [`redact_headers`]' decision, not a second list.
fn mask_raw_credentials(text: &str, secrets: &SecretValues) -> String {
    let is_credential = |name: &str| {
        redact_headers(&[(name.to_owned(), String::new())], secrets)
            .first()
            .is_some_and(|(_, value)| value == MASK)
    };
    let mut pending_row_value = false;
    let mut masked = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let strings = json_strings(line);
        let mut spans = Vec::new();
        for (index, (_, end, key)) in strings.iter().enumerate() {
            let is_key = line
                .get(*end + 1..)
                .is_some_and(|rest| rest.trim_start().starts_with(':'));
            let Some((value_start, value_end, value)) = strings.get(index + 1) else {
                continue;
            };
            if !is_key {
                continue;
            }
            if is_credential(key) {
                spans.push((*value_start, *value_end));
            } else if (key == "key" || key == "name") && is_credential(value) {
                pending_row_value = true;
            } else if key == "value" && pending_row_value {
                spans.push((*value_start, *value_end));
                pending_row_value = false;
            }
        }
        if line.contains('}') && !line.contains("\"value\"") {
            pending_row_value = false;
        }
        let mut cursor = 0;
        for (span_start, span_end) in spans {
            masked.push_str(line.get(cursor..span_start).unwrap_or_default());
            masked.push_str(MASK);
            cursor = span_end;
        }
        masked.push_str(line.get(cursor..).unwrap_or_default());
    }
    masked
}

/// The JSON string literals of one line: the byte range of each one's contents (inside
/// the quotes) and the contents. Escapes are skipped, not decoded.
fn json_strings(line: &str) -> Vec<(usize, usize, String)> {
    let mut strings = Vec::new();
    let mut open = None;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        match open {
            None if character == '"' => open = Some(index + 1),
            None => {}
            Some(_) if escaped => escaped = false,
            Some(_) if character == '\\' => escaped = true,
            Some(start) if character == '"' => {
                let contents = line.get(start..index).unwrap_or_default().to_owned();
                strings.push((start, index, contents));
                open = None;
            }
            Some(_) => {}
        }
    }
    strings
}

/// The comparable fields of one side, already redacted. Free-text fields are marked so
/// they diff by line.
struct Fields {
    values: BTreeMap<String, String>,
    texts: BTreeMap<String, String>,
}

fn request_changes(
    old: Option<&Request>,
    new: Option<&Request>,
    secrets: &SecretValues,
) -> Vec<FieldChange> {
    let old = old.map(|request| request_fields(request, secrets));
    let new = new.map(|request| request_fields(request, secrets));
    let mut changes = Vec::new();
    let empty = BTreeMap::new();
    let pick = |fields: &Option<Fields>, texts: bool| -> BTreeMap<String, String> {
        fields
            .as_ref()
            .map(|fields| if texts { &fields.texts } else { &fields.values })
            .unwrap_or(&empty)
            .clone()
    };
    let (old_values, new_values) = (pick(&old, false), pick(&new, false));
    let mut names: Vec<&String> = old_values.keys().chain(new_values.keys()).collect();
    names.sort_by_key(|name| field_order(name));
    names.dedup();
    for name in names {
        let (old_value, new_value) = (old_values.get(name), new_values.get(name));
        if old_value != new_value {
            changes.push(FieldChange {
                field: name.clone(),
                values: FieldValues::Value {
                    old: old_value.cloned(),
                    new: new_value.cloned(),
                },
            });
        }
    }
    let (old_texts, new_texts) = (pick(&old, true), pick(&new, true));
    let mut names: Vec<&String> = old_texts.keys().chain(new_texts.keys()).collect();
    names.sort();
    names.dedup();
    for name in names {
        let (old_text, new_text) = (old_texts.get(name), new_texts.get(name));
        if old_text != new_text {
            changes.push(FieldChange {
                field: name.clone(),
                values: FieldValues::Lines(line_diff(
                    old_text.map_or("", String::as_str),
                    new_text.map_or("", String::as_str),
                )),
            });
        }
    }
    changes
}

/// Fields in the order a request reads: name, method, URL, then the tables, then auth.
fn field_order(name: &str) -> (u8, &str) {
    let rank = match name.split_once(' ').map_or(name, |(kind, _)| kind) {
        "name" => 0,
        "type" => 1,
        "method" => 2,
        "url" => 3,
        "param" => 4,
        "path" => 5,
        "header" => 6,
        "auth" => 7,
        _ => 8,
    };
    (rank, name)
}

fn request_fields(request: &Request, secrets: &SecretValues) -> Fields {
    let mut values = BTreeMap::new();
    let mut texts = BTreeMap::new();
    values.insert("name".to_owned(), redact_text(request.name(), secrets));
    values.insert("type".to_owned(), request.type_tag().to_owned());
    match request {
        Request::Http(http) => http_fields(http, secrets, &mut values, &mut texts),
        // Kinds without per-field comparison yet are compared as their whole JSON.
        other => {
            texts.insert("content".to_owned(), pretty(other, secrets));
        }
    }
    Fields { values, texts }
}

fn http_fields(
    request: &HttpRequest,
    secrets: &SecretValues,
    values: &mut BTreeMap<String, String>,
    texts: &mut BTreeMap<String, String>,
) {
    values.insert("method".to_owned(), request.method.as_str().to_owned());
    values.insert("url".to_owned(), redact_url(&request.url, secrets));
    table(values, "param", &request.params, |value| {
        redact_text(value, secrets)
    });
    table(values, "path variable", &request.path_variables, |value| {
        redact_text(value, secrets)
    });
    let headers: Vec<(String, String)> = request
        .headers
        .iter()
        .map(|row| (row.key.clone(), row.value.clone().unwrap_or_default()))
        .collect();
    let masked: Vec<KeyValue> = redact_headers(&headers, secrets)
        .into_iter()
        .zip(&request.headers)
        .map(|((key, value), row)| KeyValue {
            key,
            value: Some(value),
            description: None,
            enabled: row.enabled,
            extra: BTreeMap::new(),
        })
        .collect();
    table(values, "header", &masked, str::to_owned);
    // Only the kind: auth fields are credentials.
    let auth_kind = serde_json::to_value(&request.auth)
        .ok()
        .and_then(|auth| {
            auth.get("type")
                .and_then(|kind| kind.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "inherit".to_owned());
    values.insert("auth".to_owned(), auth_kind);
    let body = match &request.body {
        api_model::Body::None => String::new(),
        api_model::Body::Raw { text, .. } => redact_text(text, secrets),
        other => pretty(other, secrets),
    };
    texts.insert("body".to_owned(), body);
    let scripts = request
        .extra
        .get(SCRIPTS_KEY)
        .map(|scripts| pretty(scripts, secrets))
        .unwrap_or_default();
    texts.insert("scripts".to_owned(), scripts);
}

/// One entry per key: duplicate keys join their values, and a disabled row says so.
fn table(
    values: &mut BTreeMap<String, String>,
    kind: &str,
    rows: &[KeyValue],
    redact: impl Fn(&str) -> String,
) {
    let mut joined: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        let mut value = redact(row.value.as_deref().unwrap_or_default());
        if !row.enabled {
            value.push_str(" (disabled)");
        }
        joined.entry(row.key.clone()).or_default().push(value);
    }
    for (key, row_values) in joined {
        values.insert(format!("{kind} {key}"), row_values.join(", "));
    }
}

fn pretty(value: &impl serde::Serialize, secrets: &SecretValues) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    redact_text(&text, secrets)
}

fn line_diff(old: &str, new: &str) -> Vec<DiffLine> {
    TextDiff::from_lines(old, new)
        .iter_all_changes()
        .map(|change| DiffLine {
            tag: match change.tag() {
                ChangeTag::Equal => LineTag::Unchanged,
                ChangeTag::Delete => LineTag::Deleted,
                ChangeTag::Insert => LineTag::Inserted,
            },
            text: change.value().trim_end_matches(['\n', '\r']).to_owned(),
        })
        .collect()
}

#[cfg(test)]
#[path = "item_diff_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "item_diff_raw_tests.rs"]
mod raw_tests;

#[cfg(test)]
#[path = "item_diff_size_tests.rs"]
mod size_tests;
