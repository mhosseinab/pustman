//! Swagger 2.0 import: the document is normalised into the OpenAPI 3.x shape and
//! then imported by the same walk as 3.x, so bodies, examples, auth and folders behave
//! identically.
//!
//! The normalised document keeps every original top-level key (`definitions`,
//! `parameters`, `responses`, …), so 2.0 `$ref`s still resolve against it unchanged.

use serde_json::{Map, Value, json};

use crate::openapi::{import_document, parse_bounded, resolve, scalar_text, text};
use crate::{Collection, ImportError, ImportLimits, ImportReport, OpenApiError};

/// The HTTP methods a Swagger 2.0 path item may carry.
const OPERATION_METHODS: [&str; 7] = ["get", "put", "post", "delete", "options", "head", "patch"];

/// Parameter keys that 3.x moves under `schema`.
const SCHEMA_KEYS: [&str; 15] = [
    "type",
    "format",
    "items",
    "default",
    "enum",
    "maximum",
    "minimum",
    "exclusiveMaximum",
    "exclusiveMinimum",
    "maxLength",
    "minLength",
    "pattern",
    "maxItems",
    "minItems",
    "uniqueItems",
];

/// Import a Swagger 2.0 document, JSON or YAML.
pub fn import_swagger2(
    bytes: &[u8],
    limits: &ImportLimits,
) -> Result<(Collection, ImportReport), OpenApiError> {
    let document = parse_bounded(bytes, limits)?;
    let root = document
        .as_object()
        .ok_or_else(|| ImportError::Invalid("the document is not an object".to_owned()))?;
    match root
        .get("swagger")
        .map(|version| scalar_text(version).unwrap_or_default())
    {
        Some(version) if version == "2.0" => {}
        Some(version) => return Err(OpenApiError::UnsupportedVersion(version)),
        None => return Err(ImportError::MissingField("swagger").into()),
    }

    let mut report = ImportReport::default();
    let normalised = normalise(&document, root, &mut report);
    let Some(normalised_root) = normalised.as_object() else {
        return Err(ImportError::Invalid("the document is not an object".to_owned()).into());
    };
    let (collection, walk_report) = import_document(&normalised, normalised_root);
    report.problems.extend(walk_report.problems);
    Ok((collection, report))
}

fn normalise(document: &Value, root: &Map<String, Value>, report: &mut ImportReport) -> Value {
    let mut out = root.clone();
    out.remove("swagger");
    out.insert("openapi".to_owned(), Value::String("3.0.3".to_owned()));
    if let Some(url) = base_url(root) {
        out.insert("servers".to_owned(), json!([{ "url": url }]));
    }
    if let Some(definitions) = root.get("securityDefinitions").and_then(Value::as_object) {
        let schemes: Map<String, Value> = definitions
            .iter()
            .filter_map(|(name, scheme)| Some((name.clone(), security_scheme(scheme.as_object()?))))
            .collect();
        out.insert(
            "components".to_owned(),
            json!({ "securitySchemes": Value::Object(schemes) }),
        );
    }
    let consumes = media_types(root.get("consumes"));
    let produces = media_types(root.get("produces"));
    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        let mut normalised_paths = Map::new();
        for (path, path_item) in paths {
            let location = format!("paths.{path}");
            let Some(path_item) =
                resolve(document, path_item, &location, report).and_then(Value::as_object)
            else {
                continue;
            };
            let shared = resolved_parameters(
                document,
                path_item.get("parameters"),
                &format!("{location}.parameters(path item)"),
                report,
            );
            let mut normalised_item = Map::new();
            for method in OPERATION_METHODS {
                let Some(operation) = path_item.get(method).and_then(Value::as_object) else {
                    continue;
                };
                let location = format!("{location}.{method}");
                let operation = normalise_operation(
                    document, operation, &shared, &consumes, &produces, &location, report,
                );
                normalised_item.insert(method.to_owned(), Value::Object(operation));
            }
            normalised_paths.insert(path.clone(), Value::Object(normalised_item));
        }
        out.insert("paths".to_owned(), Value::Object(normalised_paths));
    }
    Value::Object(out)
}

/// `schemes[0]://host basePath`; without a `host` the URL is the base path alone.
fn base_url(root: &Map<String, Value>) -> Option<String> {
    let base_path = text(root, "basePath").unwrap_or_default();
    let url = match text(root, "host") {
        Some(host) => {
            let scheme = root
                .get("schemes")
                .and_then(Value::as_array)
                .and_then(|schemes| {
                    // Prefer TLS when the spec offers it.
                    let names: Vec<&str> = schemes.iter().filter_map(Value::as_str).collect();
                    names
                        .iter()
                        .find(|name| **name == "https")
                        .or_else(|| names.first())
                        .map(|name| (*name).to_owned())
                })
                .unwrap_or_else(|| "https".to_owned());
            format!("{scheme}://{host}{base_path}")
        }
        None if !base_path.is_empty() => base_path,
        None => return None,
    };
    Some(url.trim_end_matches('/').to_owned())
}

fn security_scheme(scheme: &Map<String, Value>) -> Value {
    match text(scheme, "type").as_deref() {
        Some("basic") => json!({ "type": "http", "scheme": "basic" }),
        Some("oauth2") => {
            let scopes = scheme.get("scopes").cloned().unwrap_or_else(|| json!({}));
            let mut flow = Map::new();
            for key in ["authorizationUrl", "tokenUrl"] {
                if let Some(url) = scheme.get(key) {
                    flow.insert(key.to_owned(), url.clone());
                }
            }
            flow.insert("scopes".to_owned(), scopes);
            let flow_name = match text(scheme, "flow").as_deref() {
                Some("accessCode") => "authorizationCode",
                Some("application") => "clientCredentials",
                Some("password") => "password",
                _ => "implicit",
            };
            json!({ "type": "oauth2", "flows": { flow_name: Value::Object(flow) } })
        }
        // `apiKey` has the same shape in both versions; anything else is reported by the walk.
        _ => Value::Object(scheme.clone()),
    }
}

fn media_types(value: Option<&Value>) -> Option<Vec<String>> {
    let list: Vec<String> = value?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    (!list.is_empty()).then_some(list)
}

/// A parameter list with `$ref`s followed; unresolvable entries are reported and dropped.
fn resolved_parameters(
    document: &Value,
    list: Option<&Value>,
    location: &str,
    report: &mut ImportReport,
) -> Vec<Map<String, Value>> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, parameter)| {
            resolve(document, parameter, &format!("{location}[{index}]"), report)
                .and_then(Value::as_object)
                .cloned()
        })
        .collect()
}

fn normalise_operation(
    document: &Value,
    operation: &Map<String, Value>,
    shared: &[Map<String, Value>],
    consumes: &Option<Vec<String>>,
    produces: &Option<Vec<String>>,
    location: &str,
    report: &mut ImportReport,
) -> Map<String, Value> {
    let mut out = operation.clone();
    let consumes = media_types(operation.get("consumes")).or_else(|| consumes.clone());
    let produces = media_types(operation.get("produces")).or_else(|| produces.clone());
    out.remove("consumes");
    out.remove("produces");

    // Operation-level parameters override path-level ones with the same name and location.
    let own = resolved_parameters(
        document,
        operation.get("parameters"),
        &format!("{location}.parameters"),
        report,
    );
    let mut parameters: Vec<Map<String, Value>> = Vec::new();
    for parameter in shared.iter().chain(own.iter()) {
        let key = (text(parameter, "name"), text(parameter, "in"));
        parameters.retain(|existing| (text(existing, "name"), text(existing, "in")) != key);
        parameters.push(parameter.clone());
    }

    let mut plain = Vec::new();
    let mut body = None;
    let mut form = Vec::new();
    for parameter in parameters {
        match text(&parameter, "in").as_deref() {
            Some("body") => body = Some(parameter),
            Some("formData") => form.push(parameter),
            _ => plain.push(Value::Object(parameter_3x(parameter))),
        }
    }
    out.insert("parameters".to_owned(), Value::Array(plain));

    if let Some(body) = body {
        let media_type = consumes
            .as_ref()
            .and_then(|list| list.first().cloned())
            .unwrap_or_else(|| "application/json".to_owned());
        let mut media = Map::new();
        if let Some(schema) = body.get("schema") {
            media.insert("schema".to_owned(), schema.clone());
        }
        if let Some(example) = body.get("x-example") {
            media.insert("example".to_owned(), example.clone());
        }
        out.insert(
            "requestBody".to_owned(),
            json!({ "content": { media_type: Value::Object(media) } }),
        );
    } else if !form.is_empty() {
        out.insert(
            "requestBody".to_owned(),
            form_body(&form, consumes.as_deref()),
        );
    }

    if let Some(responses) = operation.get("responses").and_then(Value::as_object) {
        let normalised: Map<String, Value> = responses
            .iter()
            .map(|(code, response)| {
                let location = format!("{location}.responses.{code}");
                let response = resolve(document, response, &location, report)
                    .and_then(Value::as_object)
                    .map(|response| response_3x(response, produces.as_deref()))
                    .unwrap_or(Value::Null);
                (code.clone(), response)
            })
            .collect();
        out.insert("responses".to_owned(), Value::Object(normalised));
    }
    out
}

/// A query/header/path parameter with its type keywords moved under `schema`.
fn parameter_3x(mut parameter: Map<String, Value>) -> Map<String, Value> {
    let mut schema = Map::new();
    for key in SCHEMA_KEYS {
        if let Some(value) = parameter.remove(key) {
            schema.insert(key.to_owned(), value);
        }
    }
    if let Some(example) = parameter.remove("x-example") {
        parameter.insert("example".to_owned(), example);
    }
    if !schema.is_empty() {
        parameter.insert("schema".to_owned(), Value::Object(schema));
    }
    parameter
}

/// `formData` parameters → one object schema. Files force `multipart/form-data`.
fn form_body(form: &[Map<String, Value>], consumes: Option<&[String]>) -> Value {
    let mut properties = Map::new();
    let mut has_file = false;
    for parameter in form {
        let Some(name) = text(parameter, "name") else {
            continue;
        };
        let schema = if text(parameter, "type").as_deref() == Some("file") {
            has_file = true;
            json!({ "type": "string", "format": "binary" })
        } else {
            Value::Object(parameter_3x(parameter.clone()))
                .get("schema")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "string" }))
        };
        properties.insert(name, schema);
    }
    let multipart = has_file
        || consumes.is_some_and(|list| {
            list.iter()
                .any(|media_type| media_type.starts_with("multipart/form-data"))
        });
    let media_type = if multipart {
        "multipart/form-data"
    } else {
        "application/x-www-form-urlencoded"
    };
    json!({ "content": { media_type: {
        "schema": { "type": "object", "properties": Value::Object(properties) }
    } } })
}

/// `schema` + `examples: { mime: value }` → `content: { mime: { schema, example } }`.
fn response_3x(response: &Map<String, Value>, produces: Option<&[String]>) -> Value {
    let mut out = response.clone();
    let schema = out.remove("schema");
    let examples = out.remove("examples");
    let mut content = Map::new();
    if let Some(examples) = examples.as_ref().and_then(Value::as_object) {
        for (media_type, example) in examples {
            let mut media = Map::new();
            if let Some(schema) = &schema {
                media.insert("schema".to_owned(), schema.clone());
            }
            media.insert("example".to_owned(), example.clone());
            content.insert(media_type.clone(), Value::Object(media));
        }
    }
    if content.is_empty()
        && let Some(schema) = schema
    {
        let media_type = produces
            .and_then(|list| list.first().cloned())
            .unwrap_or_else(|| "application/json".to_owned());
        content.insert(media_type, json!({ "schema": schema }));
    }
    if !content.is_empty() {
        out.insert("content".to_owned(), Value::Object(content));
    }
    Value::Object(out)
}

#[cfg(test)]
#[path = "openapi_swagger2_tests.rs"]
mod tests;
