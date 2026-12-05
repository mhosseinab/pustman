//! OpenAPI 3.0.x / 3.1.x import: operations → a [`Collection`] (ADR-0010 (a)).
//!
//! Specs are **untrusted data** (AGENTS.md › Security): the input size is bounded before
//! parsing, nesting depth is bounded while converting to `serde_json::Value`, local `$ref`s
//! resolve with a hop cap and cycle detection, and external `$ref`s are reported, never
//! fetched. Real-world specs violate the strict models, so the walk is lenient: whatever it
//! cannot map is skipped and listed in the [`ImportReport`].

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::openapi_body;
use crate::{
    Auth, Body, Child, Collection, Folder, HttpRequest, ImportError, ImportLimits, ImportReport,
    ItemId, KeyValue, Method, Request, Variable, VariableKind,
};

/// Local `$ref` hops followed before giving up on a chain.
const MAX_REF_HOPS: usize = 32;

/// The HTTP methods an OpenAPI path item may carry, in the order the spec lists them.
const OPERATION_METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Why an OpenAPI import refused its input.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenApiError {
    /// Size, depth or syntax: the same failures a Postman import reports.
    Import(ImportError),
    /// A document that declares a version this importer does not read (Swagger `2.0`, …).
    UnsupportedVersion(String),
}

impl From<ImportError> for OpenApiError {
    fn from(error: ImportError) -> Self {
        OpenApiError::Import(error)
    }
}

/// Import an OpenAPI 3.0.x or 3.1.x document, JSON or YAML.
pub fn import_openapi(
    bytes: &[u8],
    limits: &ImportLimits,
) -> Result<(Collection, ImportReport), OpenApiError> {
    let document = parse_bounded(bytes, limits)?;
    let root = document
        .as_object()
        .ok_or_else(|| ImportError::Invalid("the document is not an object".to_owned()))?;
    check_version(root)?;
    Ok(import_document(&document, root))
}

/// The walk over a parsed 3.x-shaped document. Swagger 2.0 reaches it after
/// `openapi_swagger2` normalises the document into this shape.
pub(crate) fn import_document(
    document: &Value,
    root: &Map<String, Value>,
) -> (Collection, ImportReport) {
    let mut report = ImportReport::default();
    let info = root.get("info").and_then(Value::as_object);
    let mut collection = Collection {
        id: ItemId::new(),
        name: info
            .and_then(|info| text(info, "title"))
            .unwrap_or_else(|| "Imported API".to_owned()),
        description: info.and_then(|info| text(info, "description")),
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: Vec::new(),
        children: Vec::new(),
        extra: BTreeMap::new(),
    };
    if let Some(security) = root.get("security") {
        collection.auth = openapi_body::security_auth(document, security, "document", &mut report);
    }
    if let Some(base_url) = first_server_url(root) {
        collection.variables.push(Variable {
            key: "baseUrl".to_owned(),
            value: Some(base_url),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        });
    }

    let tag_descriptions: BTreeMap<String, String> = root
        .get("tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .filter_map(|tag| Some((text(tag, "name")?, text(tag, "description")?)))
        .collect();

    let Some(paths) = root.get("paths").and_then(Value::as_object) else {
        report.note("paths", "no paths: the collection is empty");
        note_webhooks(root, &mut report);
        return (collection, report);
    };
    for (path, path_item) in paths {
        let location = format!("paths.{path}");
        let Some(path_item) =
            resolve(document, path_item, &location, &mut report).and_then(Value::as_object)
        else {
            continue;
        };
        let shared_parameters = path_item.get("parameters");
        for method in OPERATION_METHODS {
            let Some(operation) = path_item.get(method).and_then(Value::as_object) else {
                continue;
            };
            let location = format!("{location}.{method}");
            let request = import_operation(
                document,
                path,
                method,
                operation,
                shared_parameters,
                &location,
                &mut report,
            );
            let tag = operation
                .get("tags")
                .and_then(Value::as_array)
                .and_then(|tags| tags.first())
                .and_then(Value::as_str);
            place(&mut collection, tag, &tag_descriptions, request);
            note_callbacks_and_links(document, operation, &location, &mut report);
        }
    }
    note_webhooks(root, &mut report);
    (collection, report)
}

/// Webhooks (3.1) are server-initiated, so they have no request to import; say so per webhook.
fn note_webhooks(root: &Map<String, Value>, report: &mut ImportReport) {
    for name in root
        .get("webhooks")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::keys)
    {
        report.note(format!("webhooks.{name}"), "webhook skipped: not imported");
    }
}

/// Callbacks and response links have no Postman equivalent; each dropped one gets a note.
fn note_callbacks_and_links(
    document: &Value,
    operation: &Map<String, Value>,
    location: &str,
    report: &mut ImportReport,
) {
    for name in operation
        .get("callbacks")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::keys)
    {
        report.note(
            format!("{location}.callbacks.{name}"),
            "callback skipped: not imported",
        );
    }
    let Some(responses) = operation.get("responses").and_then(Value::as_object) else {
        return;
    };
    for (status, response) in responses {
        // Unresolvable response refs are already reported by the examples pass.
        let mut ignored = ImportReport::default();
        let Some(response) =
            resolve(document, response, location, &mut ignored).and_then(Value::as_object)
        else {
            continue;
        };
        for name in response
            .get("links")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(Map::keys)
        {
            report.note(
                format!("{location}.responses.{status}.links.{name}"),
                "link skipped: not imported",
            );
        }
    }
}

/// Bound the input, then parse JSON (a leading `{`) or YAML into a depth-checked value.
pub(crate) fn parse_bounded(bytes: &[u8], limits: &ImportLimits) -> Result<Value, ImportError> {
    if bytes.len() > limits.max_bytes {
        return Err(ImportError::TooLarge {
            size: bytes.len(),
            limit: limits.max_bytes,
        });
    }
    let first = bytes.iter().find(|byte| !byte.is_ascii_whitespace());
    if first == Some(&b'{') {
        // serde_json's own recursion limit keeps the parse itself off a deep stack.
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|error| ImportError::Invalid(error.to_string()))?;
        if depth_exceeds(&value, limits.max_depth) {
            return Err(ImportError::TooDeep {
                limit: limits.max_depth,
            });
        }
        Ok(value)
    } else {
        // serde_yaml_ng bounds recursion and alias expansion while parsing.
        let value: serde_yaml_ng::Value = serde_yaml_ng::from_slice(bytes)
            .map_err(|error| ImportError::Invalid(error.to_string()))?;
        yaml_to_json(value, limits.max_depth, 0)
    }
}

fn depth_exceeds(value: &Value, remaining: usize) -> bool {
    match value {
        Value::Array(items) => {
            remaining == 0 || items.iter().any(|item| depth_exceeds(item, remaining - 1))
        }
        Value::Object(fields) => {
            remaining == 0
                || fields
                    .values()
                    .any(|item| depth_exceeds(item, remaining - 1))
        }
        _ => false,
    }
}

/// YAML → JSON value. Non-string keys (`200:` response codes) become their text, which
/// `serde_json::Value` alone would refuse.
fn yaml_to_json(
    value: serde_yaml_ng::Value,
    max_depth: usize,
    depth: usize,
) -> Result<Value, ImportError> {
    use serde_yaml_ng::Value as Yaml;

    let nested = |depth: usize| {
        if depth >= max_depth {
            Err(ImportError::TooDeep { limit: max_depth })
        } else {
            Ok(depth + 1)
        }
    };
    Ok(match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(flag) => Value::Bool(flag),
        Yaml::Number(number) => yaml_number(&number),
        Yaml::String(text) => Value::String(text),
        Yaml::Sequence(items) => {
            let depth = nested(depth)?;
            Value::Array(
                items
                    .into_iter()
                    .map(|item| yaml_to_json(item, max_depth, depth))
                    .collect::<Result<_, _>>()?,
            )
        }
        Yaml::Mapping(entries) => {
            let depth = nested(depth)?;
            let mut object = Map::new();
            for (key, item) in entries {
                let key = match key {
                    Yaml::String(text) => text,
                    Yaml::Number(number) => number.to_string(),
                    Yaml::Bool(flag) => flag.to_string(),
                    Yaml::Null => "null".to_owned(),
                    _ => {
                        return Err(ImportError::Invalid(
                            "a mapping key is not a scalar".to_owned(),
                        ));
                    }
                };
                object.insert(key, yaml_to_json(item, max_depth, depth)?);
            }
            Value::Object(object)
        }
        Yaml::Tagged(tagged) => yaml_to_json(tagged.value, max_depth, depth)?,
    })
}

fn yaml_number(number: &serde_yaml_ng::Number) -> Value {
    if let Some(integer) = number.as_i64() {
        Value::from(integer)
    } else if let Some(integer) = number.as_u64() {
        Value::from(integer)
    } else {
        number
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map_or(Value::Null, Value::Number)
    }
}

fn check_version(root: &Map<String, Value>) -> Result<(), OpenApiError> {
    if let Some(version) = root.get("openapi") {
        let version = scalar_text(version).unwrap_or_default();
        if version.starts_with("3.0") || version.starts_with("3.1") {
            return Ok(());
        }
        return Err(OpenApiError::UnsupportedVersion(version));
    }
    if let Some(version) = root.get("swagger") {
        return Err(OpenApiError::UnsupportedVersion(
            scalar_text(version).unwrap_or_default(),
        ));
    }
    Err(ImportError::MissingField("openapi").into())
}

/// The first server's URL with its `{variables}` replaced by their defaults.
fn first_server_url(root: &Map<String, Value>) -> Option<String> {
    let server = root
        .get("servers")
        .and_then(Value::as_array)
        .and_then(|servers| servers.first())
        .and_then(Value::as_object)?;
    let mut url = text(server, "url")?;
    if let Some(variables) = server.get("variables").and_then(Value::as_object) {
        for (name, variable) in variables {
            if let Some(default) = variable.get("default").and_then(scalar_text) {
                url = url.replace(&format!("{{{name}}}"), &default);
            }
        }
    }
    Some(url.trim_end_matches('/').to_owned())
}

/// Follow `$ref` chains inside the document. External refs, dangling refs and cycles are
/// reported and yield `None`.
pub(crate) fn resolve<'a>(
    document: &'a Value,
    value: &'a Value,
    location: &str,
    report: &mut ImportReport,
) -> Option<&'a Value> {
    let mut current = value;
    let mut seen: Vec<&str> = Vec::new();
    while let Some(reference) = current.get("$ref").and_then(Value::as_str) {
        let Some(pointer) = reference.strip_prefix('#') else {
            report.note(
                location,
                format!("external $ref {reference:?} skipped: not fetched"),
            );
            return None;
        };
        if seen.contains(&reference) {
            report.note(
                location,
                format!("$ref cycle through {reference:?} skipped"),
            );
            return None;
        }
        if seen.len() >= MAX_REF_HOPS {
            report.note(
                location,
                format!("$ref chain longer than {MAX_REF_HOPS} hops skipped"),
            );
            return None;
        }
        seen.push(reference);
        let Some(target) = document.pointer(pointer) else {
            report.note(location, format!("$ref {reference:?} does not resolve"));
            return None;
        };
        current = target;
    }
    Some(current)
}

fn import_operation(
    document: &Value,
    path: &str,
    method: &str,
    operation: &Map<String, Value>,
    shared_parameters: Option<&Value>,
    location: &str,
    report: &mut ImportReport,
) -> HttpRequest {
    let method_token = method.to_ascii_uppercase();
    let name = text(operation, "summary")
        .or_else(|| text(operation, "operationId"))
        .unwrap_or_else(|| format!("{method_token} {path}"));
    let mut request = HttpRequest {
        id: ItemId::new(),
        name,
        method: Method::from_token(&method_token).unwrap_or(Method::Get),
        url: format!("{{{{baseUrl}}}}{}", path_with_variables(path)),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    };
    if let Some(description) = text(operation, "description") {
        request
            .extra
            .insert("description".to_owned(), Value::String(description));
    }

    // Operation-level parameters override path-level ones with the same name and location.
    let mut parameters: Vec<(String, String, &Map<String, Value>)> = Vec::new();
    let lists = [
        (
            shared_parameters,
            format!("{location}.parameters(path item)"),
        ),
        (
            operation.get("parameters"),
            format!("{location}.parameters"),
        ),
    ];
    for (list, list_location) in lists {
        for (index, parameter) in list
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let parameter_location = format!("{list_location}[{index}]");
            let Some(parameter) = resolve(document, parameter, &parameter_location, report)
                .and_then(Value::as_object)
            else {
                continue;
            };
            let (Some(name), Some(place)) = (text(parameter, "name"), text(parameter, "in")) else {
                report.note(parameter_location, "parameter without name or in skipped");
                continue;
            };
            parameters.retain(|(existing, existing_place, _)| {
                !(existing == &name && existing_place == &place)
            });
            parameters.push((name, place, parameter));
        }
    }

    for (name, place, parameter) in parameters {
        let required = parameter
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let row = KeyValue {
            key: name,
            value: parameter_value(parameter),
            description: text(parameter, "description"),
            enabled: required,
            extra: BTreeMap::new(),
        };
        match place.as_str() {
            "path" => request.path_variables.push(KeyValue {
                enabled: true,
                ..row
            }),
            "query" => request.params.push(row),
            "header" => request.headers.push(row),
            other => report.note(
                location,
                format!("{other:?} parameter {:?} skipped", row.key),
            ),
        }
    }

    let (body, content_type) = openapi_body::request_body(document, operation, location, report);
    request.body = body;
    if let Some(content_type) = content_type
        && !request
            .headers
            .iter()
            .any(|header| header.key.eq_ignore_ascii_case("content-type"))
    {
        request
            .headers
            .push(openapi_body::content_type_row(&content_type));
    }
    // An absent `security` inherits the document's; `[]` explicitly turns auth off.
    if let Some(security) = operation.get("security") {
        request.auth = openapi_body::security_auth(document, security, location, report);
    }
    request.examples =
        openapi_body::response_examples(document, operation, &request, location, report);
    request
}

/// A parameter's example (or its schema's default/example) as row text.
fn parameter_value(parameter: &Map<String, Value>) -> Option<String> {
    let schema = parameter.get("schema");
    parameter
        .get("example")
        .or_else(|| schema.and_then(|schema| schema.get("default")))
        .or_else(|| schema.and_then(|schema| schema.get("example")))
        .and_then(scalar_text)
}

/// `/pets/{petId}` → `/pets/:petId`.
fn path_with_variables(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        let Some(length) = rest[start..].find('}') else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push(':');
        out.push_str(&rest[start + 1..start + length]);
        rest = &rest[start + length + 1..];
    }
    out.push_str(rest);
    out
}

/// Put `request` in the folder named by its first tag (created on first use), or at the root.
fn place(
    collection: &mut Collection,
    tag: Option<&str>,
    tag_descriptions: &BTreeMap<String, String>,
    request: HttpRequest,
) {
    let child = Child::Request(Request::Http(request));
    let id = request_id(&child);
    let Some(tag) = tag else {
        collection.order.extend(id);
        collection.children.push(child);
        return;
    };
    let existing = collection
        .children
        .iter_mut()
        .find_map(|child| match child {
            Child::Folder(folder) if folder.name == tag => Some(folder),
            _ => None,
        });
    let folder = match existing {
        Some(folder) => folder,
        None => {
            let folder = Folder {
                id: ItemId::new(),
                name: tag.to_owned(),
                description: tag_descriptions.get(tag).cloned(),
                auth: Auth::Inherit,
                children: Vec::new(),
                order: Vec::new(),
                extra: BTreeMap::new(),
            };
            collection.order.push(folder.id);
            collection.children.push(Child::Folder(folder));
            match collection.children.last_mut() {
                Some(Child::Folder(folder)) => folder,
                _ => return,
            }
        }
    };
    folder.order.extend(id);
    folder.children.push(child);
}

fn request_id(child: &Child) -> Option<ItemId> {
    match child {
        Child::Request(request) => request.id(),
        Child::Folder(folder) => Some(folder.id),
    }
}

pub(crate) fn text(object: &Map<String, Value>, name: &str) -> Option<String> {
    object.get(name).and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

#[cfg(test)]
#[path = "openapi_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "openapi_dropped_tests.rs"]
mod dropped_tests;
