//! Tests for OpenAPI bodies, response examples and security schemes.

use serde_json::{Value, json};

use crate::{
    ApiKeyLocation, Auth, Body, Child, Collection, HttpRequest, ImportLimits, ImportReport,
    OAuth2Grant, RawLanguage, Request, openapi::import_openapi,
};

fn import(spec: Value) -> (Collection, ImportReport) {
    let bytes = serde_json::to_vec(&spec).expect("the spec serializes");
    import_openapi(&bytes, &ImportLimits::default()).expect("the spec imports")
}

fn first_request(collection: &Collection) -> &HttpRequest {
    match collection.children.first() {
        Some(Child::Request(Request::Http(request))) => request,
        other => panic!("expected a root HTTP request, got {other:?}"),
    }
}

fn spec_with_operation(operation: Value) -> Value {
    json!({
        "openapi": "3.1.0",
        "info": { "title": "T", "version": "1" },
        "paths": { "/things": { "post": operation } }
    })
}

fn raw_json(body: &Body) -> Value {
    match body {
        Body::Raw {
            language: RawLanguage::Json,
            text,
            ..
        } => serde_json::from_str(text).expect("the body is JSON"),
        other => panic!("expected a raw JSON body, got {other:?}"),
    }
}

#[test]
fn explicit_example_wins_over_schema() {
    let (collection, _) = import(spec_with_operation(json!({
        "requestBody": { "content": { "application/json": {
            "schema": { "type": "object", "properties": { "name": { "type": "string" } } },
            "example": { "name": "Rex" }
        } } }
    })));
    assert_eq!(
        raw_json(&first_request(&collection).body),
        json!({ "name": "Rex" })
    );

    let (collection, _) = import(spec_with_operation(json!({
        "requestBody": { "content": { "application/json": {
            "schema": { "type": "object", "properties": { "name": { "type": "string" } } },
            "examples": { "dog": { "value": { "name": "Fido" } } }
        } } }
    })));
    assert_eq!(
        raw_json(&first_request(&collection).body),
        json!({ "name": "Fido" })
    );
}

#[test]
fn schema_example_generation_is_depth_capped() {
    let mut spec = spec_with_operation(json!({
        "requestBody": { "content": { "application/json": {
            "schema": { "$ref": "#/components/schemas/Node" }
        } } }
    }));
    spec["components"] = json!({ "schemas": { "Node": {
        "type": "object",
        "properties": {
            "id": { "type": "integer" },
            "label": { "type": "string", "example": "root" },
            "child": { "$ref": "#/components/schemas/Node" }
        }
    } } });
    let (collection, _) = import(spec);
    let body = raw_json(&first_request(&collection).body);
    assert_eq!(body["id"], json!(0));
    assert_eq!(body["label"], json!("root"));

    let mut depth = 0;
    let mut node = &body;
    while let Some(child) = node.get("child").filter(|child| child.is_object()) {
        node = child;
        depth += 1;
    }
    assert!(depth > 0, "the recursive schema nests at least once");
    assert!(
        depth < 16,
        "the recursive schema stops at the cap, got {depth}"
    );
}

#[test]
fn form_and_multipart_content_types_map_to_body_modes() {
    let schema = json!({ "type": "object", "properties": {
        "name": { "type": "string", "example": "Rex" },
        "photo": { "type": "string", "format": "binary" }
    } });
    let (collection, _) = import(spec_with_operation(json!({
        "requestBody": { "content": { "application/x-www-form-urlencoded": { "schema": schema } } }
    })));
    match &first_request(&collection).body {
        Body::UrlEncoded { fields, .. } => {
            let name = fields.iter().find(|field| field.key == "name");
            assert_eq!(name.and_then(|field| field.value.as_deref()), Some("Rex"));
        }
        other => panic!("expected url-encoded, got {other:?}"),
    }

    let (collection, _) = import(spec_with_operation(json!({
        "requestBody": { "content": { "multipart/form-data": { "schema": schema } } }
    })));
    match &first_request(&collection).body {
        Body::FormData { fields, .. } => {
            let keys: Vec<&str> = fields.iter().map(|field| field.key.as_str()).collect();
            assert_eq!(keys, ["name", "photo"]);
            let photo = fields.iter().find(|field| field.key == "photo");
            assert!(photo.is_some_and(|field| field.file.is_some() && field.value.is_none()));
        }
        other => panic!("expected form-data, got {other:?}"),
    }
}

#[test]
fn bearer_and_api_key_schemes_map_to_auth() {
    let spec = json!({
        "openapi": "3.0.3",
        "info": { "title": "T", "version": "1" },
        "security": [{ "token": [] }],
        "components": { "securitySchemes": {
            "token": { "type": "http", "scheme": "Bearer" },
            "key": { "type": "apiKey", "in": "query", "name": "api_key" }
        } },
        "paths": {
            "/a": { "get": {} },
            "/b": { "get": { "security": [{ "key": [] }] } },
            "/c": { "get": { "security": [] } }
        }
    });
    let (collection, report) = import(spec);
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert!(matches!(collection.auth, Auth::Bearer { token: None, .. }));
    let auths: Vec<&Auth> = collection
        .children
        .iter()
        .map(|child| match child {
            Child::Request(Request::Http(request)) => &request.auth,
            other => panic!("unexpected child {other:?}"),
        })
        .collect();
    assert!(matches!(auths[0], Auth::Inherit));
    match auths[1] {
        Auth::ApiKey { key, location, .. } => {
            assert_eq!(key.as_deref(), Some("api_key"));
            assert_eq!(*location, Some(ApiKeyLocation::Query));
        }
        other => panic!("expected an API key, got {other:?}"),
    }
    assert!(matches!(auths[2], Auth::None));
}

#[test]
fn oauth2_authorization_code_flow_maps_urls_and_scopes() {
    let spec = json!({
        "openapi": "3.0.3",
        "info": { "title": "T", "version": "1" },
        "security": [{ "oauth": ["read:pets", "write:pets"] }],
        "components": { "securitySchemes": { "oauth": {
            "type": "oauth2",
            "flows": { "authorizationCode": {
                "authorizationUrl": "https://auth.example.test/authorize",
                "tokenUrl": "https://auth.example.test/token",
                "scopes": { "read:pets": "read", "write:pets": "write", "admin": "all" }
            } }
        } } },
        "paths": {}
    });
    let (collection, _) = import(spec);
    let Auth::OAuth2(oauth) = &collection.auth else {
        panic!("expected OAuth2, got {:?}", collection.auth);
    };
    assert_eq!(
        oauth.grant,
        OAuth2Grant::AuthorizationCode {
            auth_url: "https://auth.example.test/authorize".to_owned(),
            use_pkce: true,
        }
    );
    assert_eq!(oauth.token_url, "https://auth.example.test/token");
    assert_eq!(oauth.scope, "read:pets write:pets");
}

#[test]
fn unknown_scheme_is_reported_and_preserved() {
    let spec = json!({
        "openapi": "3.1.0",
        "info": { "title": "T", "version": "1" },
        "security": [{ "oidc": [] }],
        "components": { "securitySchemes": { "oidc": {
            "type": "openIdConnect",
            "openIdConnectUrl": "https://auth.example.test/.well-known/openid-configuration"
        } } },
        "paths": {}
    });
    let (collection, report) = import(spec);
    let Auth::Unsupported(raw) = &collection.auth else {
        panic!("expected Unsupported, got {:?}", collection.auth);
    };
    assert_eq!(raw["scheme"]["type"], json!("openIdConnect"));
    assert_eq!(raw["name"], json!("oidc"));
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.detail.contains("openIdConnect")),
        "{:?}",
        report.problems
    );
}

#[test]
fn response_examples_become_saved_examples() {
    let (collection, _) = import(spec_with_operation(json!({
        "responses": {
            "201": {
                "description": "Created",
                "content": { "application/json": { "example": { "id": 7 } } }
            },
            "400": {
                "description": "Bad input",
                "content": { "application/json": {
                    "schema": { "type": "object" },
                    "examples": { "missing": { "value": { "error": "name required" } } }
                } }
            },
            "500": {
                "description": "No example",
                "content": { "application/json": { "schema": { "type": "object" } } }
            }
        }
    })));
    let request = first_request(&collection);
    let statuses: Vec<u16> = request
        .examples
        .iter()
        .map(|example| example.response.status)
        .collect();
    assert_eq!(statuses, [201, 400]);
    let created = &request.examples[0];
    assert_eq!(
        serde_json::from_str::<Value>(&created.response.body).expect("JSON body"),
        json!({ "id": 7 })
    );
    assert!(created.response.headers.iter().any(|header| {
        header.key == "Content-Type" && header.value.as_deref() == Some("application/json")
    }));
    assert!(request.examples[1].name.contains("missing"));
}
