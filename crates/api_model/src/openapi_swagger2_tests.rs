//! Tests for Swagger 2.0 → `Collection` through the 3.x walk.

use serde_json::{Value, json};

use crate::{
    ApiKeyLocation, Auth, Body, Child, Collection, HttpRequest, ImportLimits, ImportReport,
    OAuth2Grant, RawLanguage, Request, import_swagger2,
};

fn petstore() -> (Collection, ImportReport) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/openapi/petstore-2.0.json");
    let bytes = std::fs::read(&path).expect("the fixture exists");
    import_swagger2(&bytes, &ImportLimits::default()).expect("the spec imports")
}

fn http_requests(children: &[Child]) -> Vec<&HttpRequest> {
    let mut found = Vec::new();
    for child in children {
        match child {
            Child::Folder(folder) => found.extend(http_requests(&folder.children)),
            Child::Request(Request::Http(request)) => found.push(request),
            Child::Request(_) => {}
        }
    }
    found
}

fn find<'a>(collection: &'a Collection, name: &str) -> &'a HttpRequest {
    http_requests(&collection.children)
        .into_iter()
        .find(|request| request.name == name)
        .unwrap_or_else(|| panic!("no request named {name:?}"))
}

fn header<'a>(request: &'a HttpRequest, key: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|row| row.key.eq_ignore_ascii_case(key))
        .and_then(|row| row.value.as_deref())
}

#[test]
fn petstore_20_matches_operation_count() {
    let (collection, report) = petstore();
    assert_eq!(collection.name, "Swagger Petstore 2.0");
    assert_eq!(http_requests(&collection.children).len(), 8);
    let folders: Vec<&str> = collection
        .children
        .iter()
        .filter_map(|child| match child {
            Child::Folder(folder) => Some(folder.name.as_str()),
            Child::Request(_) => None,
        })
        .collect();
    assert_eq!(folders, ["pet", "user"]);
    assert!(report.problems.is_empty(), "{:?}", report.problems);

    let by_id = find(&collection, "Find pet by ID");
    assert_eq!(by_id.url, "{{baseUrl}}/pet/:petId");
    assert_eq!(
        by_id.path_variables.first().map(|row| row.key.as_str()),
        Some("petId")
    );
    let by_status = find(&collection, "Finds Pets by status");
    assert_eq!(
        by_status
            .params
            .first()
            .and_then(|row| row.value.as_deref()),
        Some("available")
    );
}

#[test]
fn body_parameter_becomes_json_body() {
    let (collection, _) = petstore();
    let add = find(&collection, "Add a new pet");
    let Body::Raw {
        language: RawLanguage::Json,
        text,
        ..
    } = &add.body
    else {
        panic!("expected a raw JSON body, got {:?}", add.body);
    };
    let body: Value = serde_json::from_str(text).expect("the body is JSON");
    assert_eq!(body["name"], json!("doggie"));
    assert_eq!(header(add, "Content-Type"), Some("application/json"));

    // A 2.0 response `examples` map becomes a saved example.
    let update = find(&collection, "Update an existing pet");
    let example = update.examples.first().expect("an example");
    assert_eq!(example.response.status, 200);
    assert!(example.response.body.contains("doggie"));
}

#[test]
fn form_data_parameters_become_form_body() {
    let (collection, _) = petstore();
    let form = find(&collection, "Updates a pet with form data");
    let Body::UrlEncoded { fields, .. } = &form.body else {
        panic!("expected a urlencoded body, got {:?}", form.body);
    };
    let keys: Vec<&str> = fields.iter().map(|field| field.key.as_str()).collect();
    assert_eq!(keys, ["name", "status"]);
    assert_eq!(
        fields.first().and_then(|field| field.value.as_deref()),
        Some("Rex")
    );
    assert_eq!(
        header(form, "Content-Type"),
        Some("application/x-www-form-urlencoded")
    );

    let upload = find(&collection, "uploads an image");
    let Body::FormData { fields, .. } = &upload.body else {
        panic!("expected a multipart body, got {:?}", upload.body);
    };
    let file = fields
        .iter()
        .find(|field| field.key == "file")
        .expect("the file field");
    assert!(file.file.is_some());
    // The path-level petId parameter still applies to the upload operation's URL.
    assert_eq!(upload.url, "{{baseUrl}}/pet/:petId/uploadImage");
}

#[test]
fn host_base_path_and_scheme_build_base_url() {
    let (collection, _) = petstore();
    let base_url = collection
        .variables
        .iter()
        .find(|variable| variable.key == "baseUrl")
        .and_then(|variable| variable.value.as_deref());
    // `https` is preferred when the spec lists it.
    assert_eq!(base_url, Some("https://petstore.swagger.io/v2"));

    let only_http = br#"{ "swagger": "2.0", "info": { "title": "T", "version": "1" },
        "host": "api.example.test:8080", "basePath": "/", "schemes": ["http"], "paths": {} }"#;
    let (collection, _) =
        import_swagger2(only_http, &ImportLimits::default()).expect("the spec imports");
    assert_eq!(
        collection
            .variables
            .first()
            .and_then(|variable| variable.value.as_deref()),
        Some("http://api.example.test:8080")
    );
}

#[test]
fn security_definitions_map_like_3x() {
    let (collection, _) = petstore();
    assert!(matches!(
        &collection.auth,
        Auth::ApiKey { key: Some(key), location: Some(ApiKeyLocation::Header), .. } if key == "api_key"
    ));
    match &find(&collection, "Add a new pet").auth {
        Auth::OAuth2(oauth) => {
            assert!(matches!(
                &oauth.grant,
                OAuth2Grant::AuthorizationCode { auth_url, .. }
                    if auth_url == "https://petstore.swagger.io/oauth/authorize"
            ));
            assert_eq!(oauth.token_url, "https://petstore.swagger.io/oauth/token");
            assert_eq!(oauth.scope, "write:pets");
        }
        other => panic!("expected OAuth 2.0, got {other:?}"),
    }
    assert!(matches!(
        find(&collection, "Deletes a pet").auth,
        Auth::Basic { .. }
    ));
    assert!(matches!(
        find(&collection, "Logs user into the system").auth,
        Auth::None
    ));
    assert!(matches!(
        find(&collection, "Finds Pets by status").auth,
        Auth::Inherit
    ));
}
