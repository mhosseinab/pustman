//! OpenAPI request bodies, response examples and security schemes.
//!
//! Bodies come from an explicit `example`/`examples` first, else from an example generated
//! out of the schema. The spec is untrusted: generation is capped in depth and in total
//! nodes, so a recursive or very wide schema cannot blow up the import.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::openapi::{resolve, scalar_text, text};
use crate::{
    ApiKeyLocation, Auth, Body, Example, ExampleResponse, FormField, HttpRequest, ImportReport,
    KeyValue, OAuth2Auth, OAuth2Grant, RawLanguage, Request,
};

/// Schema levels a generated example descends before it stops with `null`.
const MAX_EXAMPLE_DEPTH: usize = 8;
/// Values a generated example may contain in total.
const MAX_EXAMPLE_NODES: usize = 1_000;

/// The request body and the `Content-Type` header that goes with it, if any.
pub(crate) fn request_body(
    document: &Value,
    operation: &Map<String, Value>,
    location: &str,
    report: &mut ImportReport,
) -> (Body, Option<String>) {
    let location = format!("{location}.requestBody");
    let Some(content) = operation
        .get("requestBody")
        .and_then(|body| resolve(document, body, &location, report))
        .and_then(|body| body.get("content"))
        .and_then(Value::as_object)
    else {
        return (Body::None, None);
    };
    let Some((media_type, media)) = pick_media_type(content) else {
        return (Body::None, None);
    };
    let value = media_example(document, media, &location, report).unwrap_or(Value::Null);
    let essence = essence(media_type);
    let body = match essence.as_str() {
        "application/x-www-form-urlencoded" => Body::UrlEncoded {
            fields: object_fields(&value)
                .map(|(key, value)| KeyValue {
                    key,
                    value,
                    description: None,
                    enabled: true,
                    extra: BTreeMap::new(),
                })
                .collect(),
            extra: BTreeMap::new(),
        },
        "multipart/form-data" => {
            let binary = binary_properties(document, media, &location, report);
            let fields = object_fields(&value)
                .map(|(key, value)| {
                    let is_file = binary.contains(&key);
                    FormField {
                        value: if is_file { None } else { value },
                        file: is_file.then(String::new),
                        key,
                        content_type: None,
                        description: None,
                        enabled: true,
                        extra: BTreeMap::new(),
                    }
                })
                .collect();
            // The engine writes the boundary into the header, so none is set here.
            return (
                Body::FormData {
                    fields,
                    extra: BTreeMap::new(),
                },
                None,
            );
        }
        _ => Body::Raw {
            language: raw_language(&essence),
            text: body_text(&value),
            extra: BTreeMap::new(),
        },
    };
    (body, Some(media_type.to_owned()))
}

/// Saved examples from every response that carries an explicit example.
pub(crate) fn response_examples(
    document: &Value,
    operation: &Map<String, Value>,
    request: &HttpRequest,
    location: &str,
    report: &mut ImportReport,
) -> Vec<Example> {
    let Some(responses) = operation.get("responses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut snapshot = request.clone();
    snapshot.examples.clear();
    let mut examples = Vec::new();
    for (code, response) in responses {
        let location = format!("{location}.responses.{code}");
        let Some(response) =
            resolve(document, response, &location, report).and_then(Value::as_object)
        else {
            continue;
        };
        let Some((media_type, media)) = response
            .get("content")
            .and_then(Value::as_object)
            .and_then(pick_media_type)
        else {
            continue;
        };
        let Some(media) = media.as_object() else {
            continue;
        };
        let named = explicit_examples(document, media, &location, report);
        if named.is_empty() {
            continue;
        }
        let Ok(status) = code.parse::<u16>() else {
            report.note(&location, "example for a non-numeric status skipped");
            continue;
        };
        let description = text(response, "description").unwrap_or_else(|| code.clone());
        for (example_name, value) in named {
            examples.push(Example {
                name: match example_name {
                    Some(example_name) => format!("{code} {description} ({example_name})"),
                    None => format!("{code} {description}"),
                },
                request: Request::Http(snapshot.clone()),
                response: ExampleResponse {
                    status,
                    headers: vec![content_type_row(media_type)],
                    body: body_text(&value),
                    extra: BTreeMap::new(),
                },
                extra: BTreeMap::new(),
            });
        }
    }
    examples
}

/// The auth a `security` requirement list selects. `[]` and `[{}]` mean no auth.
pub(crate) fn security_auth(
    document: &Value,
    requirements: &Value,
    location: &str,
    report: &mut ImportReport,
) -> Auth {
    let Some(requirement) = requirements
        .as_array()
        .and_then(|list| list.first())
        .and_then(Value::as_object)
    else {
        return Auth::None;
    };
    let Some((name, scopes)) = requirement.iter().next() else {
        return Auth::None;
    };
    let location = format!("{location}.security.{name}");
    let Some(scheme) = document
        .get("components")
        .and_then(|components| components.get("securitySchemes"))
        .and_then(|schemes| schemes.get(name))
        .and_then(|scheme| resolve(document, scheme, &location, report))
        .and_then(Value::as_object)
    else {
        report.note(
            &location,
            format!("security scheme {name:?} is not defined"),
        );
        return Auth::Inherit;
    };
    let scopes: Vec<String> = scopes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(scalar_text)
        .collect();
    if let Some(auth) = map_scheme(scheme, &scopes) {
        return auth;
    }
    let kind = text(scheme, "type").unwrap_or_default();
    let detail = text(scheme, "scheme")
        .map(|scheme| format!("{kind} {scheme}"))
        .unwrap_or(kind);
    report.note(
        &location,
        format!("security scheme {name:?} ({detail}) is not supported: kept as-is"),
    );
    Auth::Unsupported(json!({
        "type": "openapi_security_scheme",
        "name": name,
        "scheme": Value::Object(scheme.clone()),
    }))
}

fn map_scheme(scheme: &Map<String, Value>, scopes: &[String]) -> Option<Auth> {
    match text(scheme, "type")?.as_str() {
        "http" => match text(scheme, "scheme")?.to_ascii_lowercase().as_str() {
            "basic" => Some(Auth::Basic {
                username: None,
                password: None,
                extra: BTreeMap::new(),
            }),
            "bearer" => Some(Auth::Bearer {
                token: None,
                extra: BTreeMap::new(),
            }),
            _ => None,
        },
        "apiKey" => {
            let location = match text(scheme, "in")?.as_str() {
                "header" => ApiKeyLocation::Header,
                "query" => ApiKeyLocation::Query,
                _ => return None,
            };
            Some(Auth::ApiKey {
                key: text(scheme, "name"),
                value: None,
                location: Some(location),
                extra: BTreeMap::new(),
            })
        }
        "oauth2" => oauth2(scheme.get("flows")?.as_object()?, scopes).map(Auth::OAuth2),
        _ => None,
    }
}

/// The first flow we model, preferring the browser flow with PKCE.
fn oauth2(flows: &Map<String, Value>, scopes: &[String]) -> Option<OAuth2Auth> {
    let flow_names = [
        "authorizationCode",
        "clientCredentials",
        "password",
        "implicit",
    ];
    let (name, flow) = flow_names
        .iter()
        .find_map(|name| Some((*name, flows.get(*name)?.as_object()?)))?;
    let auth_url = text(flow, "authorizationUrl").unwrap_or_default();
    let grant = match name {
        "authorizationCode" => OAuth2Grant::AuthorizationCode {
            auth_url,
            use_pkce: true,
        },
        "clientCredentials" => OAuth2Grant::ClientCredentials,
        "password" => OAuth2Grant::Password {
            username: String::new(),
            password: String::new(),
        },
        _ => OAuth2Grant::Implicit { auth_url },
    };
    // The requirement's scopes are what the operation needs; without them, ask for all.
    let scope = if scopes.is_empty() {
        flow.get("scopes")
            .and_then(Value::as_object)
            .map(|all| all.keys().cloned().collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    } else {
        scopes.join(" ")
    };
    Some(OAuth2Auth {
        grant,
        token_url: text(flow, "tokenUrl").unwrap_or_default(),
        scope,
        ..OAuth2Auth::default()
    })
}

/// JSON first (the editor's best-supported mode), then forms, then whatever is listed first.
fn pick_media_type(content: &Map<String, Value>) -> Option<(&str, &Value)> {
    let preference = |media_type: &str| {
        let essence = essence(media_type);
        if essence == "application/json" || essence.ends_with("+json") {
            0
        } else if essence == "application/x-www-form-urlencoded" {
            1
        } else if essence == "multipart/form-data" {
            2
        } else {
            3
        }
    };
    content
        .iter()
        .min_by_key(|(media_type, _)| preference(media_type))
        .map(|(media_type, media)| (media_type.as_str(), media))
}

fn essence(media_type: &str) -> String {
    media_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn raw_language(essence: &str) -> RawLanguage {
    if essence.ends_with("json") {
        RawLanguage::Json
    } else if essence.ends_with("xml") {
        RawLanguage::Xml
    } else if essence == "text/html" {
        RawLanguage::Html
    } else {
        RawLanguage::Text
    }
}

pub(crate) fn content_type_row(media_type: &str) -> KeyValue {
    KeyValue {
        key: "Content-Type".to_owned(),
        value: Some(media_type.to_owned()),
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    }
}

/// Strings stay as they are; anything else is pretty JSON.
fn body_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn object_fields(value: &Value) -> impl Iterator<Item = (String, Option<String>)> + '_ {
    value.as_object().into_iter().flatten().map(|(key, value)| {
        let text = match value {
            Value::Null => None,
            Value::Array(_) | Value::Object(_) => Some(value.to_string()),
            scalar => scalar_text(scalar),
        };
        (key.clone(), text)
    })
}

/// Property names a form schema marks as files (`format: binary`).
fn binary_properties(
    document: &Value,
    media: &Value,
    location: &str,
    report: &mut ImportReport,
) -> Vec<String> {
    let Some(schema) = media
        .get("schema")
        .and_then(|schema| resolve(document, schema, location, report))
    else {
        return Vec::new();
    };
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    properties
        .iter()
        .filter(|(_, property)| {
            resolve(document, property, location, report)
                .and_then(|property| property.get("format"))
                .and_then(Value::as_str)
                .is_some_and(|format| format == "binary" || format == "base64")
        })
        .map(|(name, _)| name.clone())
        .collect()
}

/// A media type's explicit `example`, else its first `examples` entry, else an example
/// built from its schema.
fn media_example(
    document: &Value,
    media: &Value,
    location: &str,
    report: &mut ImportReport,
) -> Option<Value> {
    let media = media.as_object()?;
    if let Some((_, value)) = explicit_examples(document, media, location, report)
        .into_iter()
        .next()
    {
        return Some(value);
    }
    let schema = media.get("schema")?;
    let mut budget = MAX_EXAMPLE_NODES;
    Some(generate_example(
        document,
        schema,
        MAX_EXAMPLE_DEPTH,
        &mut budget,
        location,
        report,
    ))
}

/// `example` (unnamed) or every `examples` entry's `value`, in document order.
fn explicit_examples(
    document: &Value,
    media: &Map<String, Value>,
    location: &str,
    report: &mut ImportReport,
) -> Vec<(Option<String>, Value)> {
    if let Some(example) = media.get("example") {
        return vec![(None, example.clone())];
    }
    media
        .get("examples")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, example)| {
            let example = resolve(document, example, location, report)?;
            Some((Some(name.clone()), example.get("value")?.clone()))
        })
        .collect()
}

fn generate_example(
    document: &Value,
    schema: &Value,
    depth: usize,
    budget: &mut usize,
    location: &str,
    report: &mut ImportReport,
) -> Value {
    if depth == 0 || *budget == 0 {
        return Value::Null;
    }
    *budget -= 1;
    let Some(schema) = resolve(document, schema, location, report).and_then(Value::as_object)
    else {
        return Value::Null;
    };
    if let Some(example) = schema
        .get("example")
        .or_else(|| schema.get("default"))
        .or_else(|| {
            schema
                .get("examples")
                .and_then(Value::as_array)
                .and_then(|examples| examples.first())
        })
        .or_else(|| {
            schema
                .get("enum")
                .and_then(Value::as_array)
                .and_then(|values| values.first())
        })
        .or_else(|| schema.get("const"))
    {
        return example.clone();
    }
    for combinator in ["allOf", "oneOf", "anyOf"] {
        let Some(parts) = schema.get(combinator).and_then(Value::as_array) else {
            continue;
        };
        if combinator != "allOf" {
            return parts.first().map_or(Value::Null, |part| {
                generate_example(document, part, depth - 1, budget, location, report)
            });
        }
        let mut merged = Map::new();
        for part in parts {
            if let Value::Object(fields) =
                generate_example(document, part, depth - 1, budget, location, report)
            {
                merged.extend(fields);
            }
        }
        return Value::Object(merged);
    }
    // 3.1 allows `type: [..]`; the first non-null entry decides.
    let kind = match schema.get("type") {
        Some(Value::String(kind)) => Some(kind.as_str()),
        Some(Value::Array(kinds)) => kinds
            .iter()
            .filter_map(Value::as_str)
            .find(|kind| *kind != "null"),
        _ => None,
    };
    let kind = kind.or_else(|| {
        if schema.contains_key("properties") {
            Some("object")
        } else if schema.contains_key("items") {
            Some("array")
        } else {
            None
        }
    });
    match kind {
        Some("object") => Value::Object(
            schema
                .get("properties")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(name, property)| {
                    (
                        name.clone(),
                        generate_example(document, property, depth - 1, budget, location, report),
                    )
                })
                .collect(),
        ),
        Some("array") => match schema.get("items") {
            Some(items) => Value::Array(vec![generate_example(
                document,
                items,
                depth - 1,
                budget,
                location,
                report,
            )]),
            None => Value::Array(Vec::new()),
        },
        Some("string") => Value::String(string_example(text(schema, "format").as_deref())),
        Some("integer") | Some("number") => Value::from(0),
        Some("boolean") => Value::Bool(false),
        _ => Value::Null,
    }
}

fn string_example(format: Option<&str>) -> String {
    match format {
        Some("date") => "2024-01-01",
        Some("date-time") => "2024-01-01T00:00:00Z",
        Some("email") => "user@example.com",
        Some("uuid") => "00000000-0000-0000-0000-000000000000",
        Some("uri") | Some("url") => "https://example.com",
        _ => "string",
    }
    .to_owned()
}

#[cfg(test)]
#[path = "openapi_body_tests.rs"]
mod tests;
