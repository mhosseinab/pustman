//! How each body mode becomes what the transport sends: form-data fields become multipart
//! fields (disabled ones left out, a file reference winning over a value), a binary body
//! becomes its file, and a mode this build does not model sends no body at all.

use std::collections::BTreeMap;

use api_model::{Body, FormField};
use variables::{DynamicValues, ScopeStack};

use crate::pipeline::resolve_body;
use crate::request::{MultipartValue, RequestBody};

fn field(key: &str, value: Option<&str>, file: Option<&str>, enabled: bool) -> FormField {
    FormField {
        key: key.to_string(),
        value: value.map(str::to_string),
        file: file.map(str::to_string),
        content_type: None,
        description: None,
        enabled,
        extra: BTreeMap::new(),
    }
}

fn resolve(body: &Body) -> RequestBody {
    let mut unresolved = Vec::new();
    resolve_body(
        body,
        &ScopeStack::default(),
        &mut DynamicValues::new(),
        &mut unresolved,
    )
    .unwrap_or_else(|error| panic!("the body resolves: {error:?}"))
}

#[test]
fn form_data_becomes_multipart_without_disabled_fields_and_with_files_winning() {
    let body = Body::FormData {
        fields: vec![
            field("name", Some("alice"), None, true),
            field("draft", Some("left out"), None, false),
            field("avatar", Some("ignored"), Some("assets/avatar.png"), true),
        ],
        extra: BTreeMap::new(),
    };

    let RequestBody::Multipart(fields) = resolve(&body) else {
        panic!("form-data becomes a multipart body");
    };

    let names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["name", "avatar"],
        "the disabled field is not sent"
    );
    assert!(matches!(&fields[0].value, MultipartValue::Text(text) if text == "alice"));
    assert!(
        matches!(&fields[1].value, MultipartValue::File(path) if path == std::path::Path::new("assets/avatar.png")),
        "a field with a file sends the file, not its value"
    );
}

#[test]
fn a_binary_body_becomes_its_file() {
    let body = Body::Binary {
        file: "fixtures/payload.bin".to_string(),
        extra: BTreeMap::new(),
    };

    assert!(matches!(
        resolve(&body),
        RequestBody::File(path) if path == std::path::Path::new("fixtures/payload.bin")
    ));
}

#[test]
fn an_unmodelled_body_mode_sends_no_body() {
    let body = Body::Unsupported(serde_json::json!({ "mode": "graphql", "graphql": {} }));

    assert!(matches!(resolve(&body), RequestBody::None));
}
