//! Tests for OpenAPI 3.0/3.1 operations → `Collection`.

use serde_json::{Value, json};

use crate::{
    Child, Collection, HttpRequest, ImportLimits, KeyValue, Method, Request,
    openapi::{OpenApiError, import_openapi},
};

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/openapi")
        .join(name);
    std::fs::read(&path).expect("the fixture exists")
}

fn import(bytes: &[u8]) -> (Collection, crate::ImportReport) {
    import_openapi(bytes, &ImportLimits::default()).expect("the spec imports")
}

fn rows(rows: &[KeyValue]) -> Value {
    rows.iter()
        .map(|row| json!([row.key, row.value, row.enabled]))
        .collect()
}

fn request_shape(request: &HttpRequest) -> Value {
    json!({
        "name": request.name,
        "method": request.method.as_str(),
        "url": request.url,
        "params": rows(&request.params),
        "path": rows(&request.path_variables),
        "headers": rows(&request.headers),
    })
}

/// The collection without its random ids, for comparing two imports.
fn shape(children: &[Child]) -> Value {
    children
        .iter()
        .map(|child| match child {
            Child::Folder(folder) => {
                json!({ "folder": folder.name, "children": shape(&folder.children) })
            }
            Child::Request(Request::Http(request)) => request_shape(request),
            Child::Request(other) => json!({ "other": other.type_tag() }),
        })
        .collect()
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

fn named<'a>(collection: &'a Collection, name: &str) -> &'a HttpRequest {
    http_requests(&collection.children)
        .into_iter()
        .find(|request| request.name == name)
        .expect("the request exists")
}

#[test]
fn petstore_30_yields_one_request_per_operation_grouped_by_tag() {
    let (collection, _report) = import(&fixture("petstore-3.0.json"));

    assert_eq!(collection.name, "Swagger Petstore");
    assert_eq!(http_requests(&collection.children).len(), 6);

    let top: Vec<String> = collection
        .children
        .iter()
        .map(|child| match child {
            Child::Folder(folder) => format!("folder:{}", folder.name),
            Child::Request(request) => format!("request:{}", request.name()),
        })
        .collect();
    assert_eq!(top, ["folder:pets", "folder:store", "request:Health check"]);
    assert_eq!(collection.order.len(), collection.children.len());

    let Some(Child::Folder(pets)) = collection.children.first() else {
        panic!("pets folder first");
    };
    let names: Vec<&str> = pets
        .children
        .iter()
        .map(|child| match child {
            Child::Request(request) => request.name(),
            Child::Folder(folder) => folder.name.as_str(),
        })
        .collect();
    // summary, then operationId, then `METHOD path`; the first tag alone picks the folder.
    assert_eq!(
        names,
        [
            "List all pets",
            "createPet",
            "Info for a specific pet",
            "DELETE /pets/{petId}"
        ]
    );
    assert_eq!(
        pets.description.as_deref(),
        Some("Everything about your pets")
    );
    assert_eq!(named(&collection, "createPet").method, Method::Post);

    let list = named(&collection, "List all pets");
    assert_eq!(list.url, "{{baseUrl}}/pets");
    // Optional parameters arrive disabled; required ones enabled.
    assert_eq!(
        rows(&list.params),
        json!([["limit", "20", false], ["status", "available", true]])
    );
    assert_eq!(rows(&list.headers), json!([["X-Trace", null, false]]));
}

#[test]
fn yaml_and_json_inputs_produce_the_same_collection() {
    let (from_json, _) = import(&fixture("petstore-3.0.json"));
    let (from_yaml, _) = import(&fixture("petstore-3.1.yaml"));

    assert_eq!(from_json.name, from_yaml.name);
    assert_eq!(from_json.description, from_yaml.description);
    assert_eq!(shape(&from_json.children), shape(&from_yaml.children));
    assert_eq!(from_json.variables, from_yaml.variables);
}

#[test]
fn path_params_become_path_variables() {
    let (collection, _) = import(&fixture("petstore-3.1.yaml"));

    let pet = named(&collection, "Info for a specific pet");
    assert_eq!(pet.url, "{{baseUrl}}/pets/:petId");
    assert_eq!(rows(&pet.path_variables), json!([["petId", null, true]]));
    assert_eq!(
        pet.path_variables
            .first()
            .and_then(|row| row.description.as_deref()),
        Some("The id of the pet")
    );

    let order = named(&collection, "Find an order");
    assert_eq!(order.url, "{{baseUrl}}/store/orders/:orderId");
    assert_eq!(
        rows(&order.path_variables),
        json!([["orderId", null, true]])
    );
    assert_eq!(rows(&order.headers), json!([["X-Request-Id", null, true]]));
}

#[test]
fn first_server_becomes_base_url_variable() {
    let (collection, _) = import(&fixture("petstore-3.0.json"));

    let variables: Vec<(&str, Option<&str>)> = collection
        .variables
        .iter()
        .map(|variable| (variable.key.as_str(), variable.value.as_deref()))
        .collect();
    // Server variables take their defaults; the second server is ignored.
    assert_eq!(
        variables,
        [("baseUrl", Some("https://eu.petstore.example/v1"))]
    );
}

#[test]
fn external_ref_is_reported_not_fetched() {
    let spec = json!({
        "openapi": "3.0.1",
        "info": { "title": "External", "version": "1" },
        "paths": {
            "/a": {
                "get": {
                    "summary": "A",
                    "parameters": [
                        { "$ref": "https://evil.example/params.yaml#/Token" },
                        { "name": "q", "in": "query", "required": true }
                    ]
                }
            }
        }
    });
    let bytes = serde_json::to_vec(&spec).expect("serializes");
    let (collection, report) = import(&bytes);

    let request = named(&collection, "A");
    assert_eq!(rows(&request.params), json!([["q", null, true]]));
    assert!(
        report.problems.iter().any(|problem| problem
            .detail
            .contains("https://evil.example/params.yaml#/Token")
            && problem.detail.contains("not fetched")),
        "{report:?}"
    );
}

#[test]
fn cyclic_ref_is_reported_and_terminates() {
    let (collection, report) = import(&fixture("cyclic-ref.json"));

    let requests = http_requests(&collection.children);
    assert_eq!(
        requests.len(),
        1,
        "the self-referencing path item is skipped"
    );
    let request = named(&collection, "Loops");
    assert_eq!(rows(&request.params), json!([["ok", null, false]]));
    let cycles = report
        .problems
        .iter()
        .filter(|problem| problem.detail.contains("cycle"))
        .count();
    assert_eq!(cycles, 2, "{report:?}");
}

#[test]
fn version_2_input_is_rejected_with_named_error() {
    let swagger =
        br#"{ "swagger": "2.0", "info": { "title": "Old", "version": "1" }, "paths": {} }"#;
    assert_eq!(
        import_openapi(swagger, &ImportLimits::default()),
        Err(OpenApiError::UnsupportedVersion("2.0".to_owned()))
    );
}
