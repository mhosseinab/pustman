//! A Binary body's file path resolves `{{variables}}` like every other body text.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{Auth, Body, HttpRequest, ItemId, Method, Variable, VariableKind};
use variables::{DynamicValues, ScopeKind, ScopeStack};

use crate::pipeline::{Warning, resolve_request};
use crate::request::RequestBody;

fn binary_request(file: &str) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "binary upload".to_string(),
        method: Method::Post,
        url: "https://example.test/upload".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::Binary {
            file: file.to_string(),
            extra: BTreeMap::new(),
        },
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn test_binary_body_file_path_resolves_its_variables() {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: "dir".to_string(),
            value: Some("/data/fixtures".to_string()),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
    );
    let (resolved, warnings) = resolve_request(
        &binary_request("{{dir}}/payload.bin"),
        &scopes,
        &mut DynamicValues::new(),
    )
    .expect("the request resolves");
    assert!(
        resolved.body == RequestBody::File(PathBuf::from("/data/fixtures/payload.bin")),
        "the file path is sent resolved"
    );
    assert!(warnings.is_empty(), "every name resolved: {warnings:?}");
}

#[test]
fn test_unresolved_name_in_binary_body_path_is_reported() {
    let (_, warnings) = resolve_request(
        &binary_request("{{missing}}/payload.bin"),
        &ScopeStack::new(),
        &mut DynamicValues::new(),
    )
    .expect("the request resolves");
    assert_eq!(
        warnings,
        vec![Warning::UnresolvedVariables(vec!["missing".to_string()])]
    );
}
