//! Request messages as proto3 JSON (REQ-GRPC-03): parse with field-path errors, print,
//! and generate an example message from a descriptor.

use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, MessageDescriptor};
use serde_json::{Map, Value, json};

/// Recursive message types are expanded this many levels deep in an example.
const MAX_RECURSION_DEPTH: usize = 3;

/// A message that does not match its type. `path` is empty for errors at the root
/// (e.g. invalid JSON), otherwise like `items[1].count` or `tags["k"]`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{}{reason}", if path.is_empty() { String::new() } else { format!("{path}: ") })]
pub struct MessageError {
    pub path: String,
    pub reason: String,
}

impl MessageError {
    fn new(path: &str, reason: impl ToString) -> Self {
        MessageError {
            path: path.to_string(),
            reason: reason.to_string(),
        }
    }
}

pub fn parse(json: &str, descriptor: &MessageDescriptor) -> Result<DynamicMessage, MessageError> {
    let value: Value = serde_json::from_str(json).map_err(|error| MessageError::new("", error))?;
    DynamicMessage::deserialize(descriptor.clone(), &value).map_err(|error| {
        // prost-reflect's errors carry no location, so find the offending field by
        // re-checking the document one field at a time.
        locate(&value, descriptor, "").unwrap_or_else(|| MessageError::new("", error))
    })
}

/// The proto3 JSON mapping of `message`, pretty-printed.
pub fn to_json(message: &DynamicMessage) -> String {
    serde_json::to_string_pretty(message).unwrap_or_else(|error| {
        log::error!("could not serialize a gRPC message as JSON: {error}");
        String::from("{}")
    })
}

/// A message with every field set to a sample of its type (one member per oneof).
pub fn example(descriptor: &MessageDescriptor) -> String {
    let value = example_message(descriptor, 0, &mut Vec::new());
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| String::from("{}"))
}

fn is_well_known(descriptor: &MessageDescriptor) -> bool {
    descriptor.full_name().starts_with("google.protobuf.")
}

fn example_message(
    descriptor: &MessageDescriptor,
    depth: usize,
    ancestors: &mut Vec<String>,
) -> Value {
    if is_well_known(descriptor) {
        return well_known_example(descriptor);
    }
    ancestors.push(descriptor.full_name().to_string());
    let mut object = Map::new();
    let mut filled_oneofs = Vec::new();
    for field in descriptor.fields() {
        if let Some(oneof) = field
            .containing_oneof()
            .filter(|oneof| !oneof.is_synthetic())
        {
            if filled_oneofs.contains(&oneof.full_name().to_string()) {
                continue;
            }
            filled_oneofs.push(oneof.full_name().to_string());
        }
        if let Kind::Message(message) = field.kind()
            && !field.is_map()
            && ancestors.iter().any(|name| name == message.full_name())
            && depth >= MAX_RECURSION_DEPTH
        {
            continue;
        }
        object.insert(
            field.json_name().to_string(),
            example_field(&field, depth, ancestors),
        );
    }
    ancestors.pop();
    Value::Object(object)
}

fn example_field(field: &FieldDescriptor, depth: usize, ancestors: &mut Vec<String>) -> Value {
    if field.is_map()
        && let Kind::Message(entry) = field.kind()
    {
        let key = match example_kind(&entry.map_entry_key_field().kind(), depth, ancestors) {
            Value::String(text) => text,
            other => other.to_string(),
        };
        let value = example_kind(&entry.map_entry_value_field().kind(), depth, ancestors);
        return json!({ key: value });
    }
    let element = example_kind(&field.kind(), depth, ancestors);
    if field.is_list() {
        Value::Array(vec![element])
    } else {
        element
    }
}

fn example_kind(kind: &Kind, depth: usize, ancestors: &mut Vec<String>) -> Value {
    match kind {
        Kind::Double | Kind::Float => json!(1.5),
        Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 | Kind::Uint32 | Kind::Fixed32 => json!(1),
        // proto3 JSON writes 64-bit integers as strings.
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 | Kind::Uint64 | Kind::Fixed64 => json!("1"),
        Kind::Bool => json!(true),
        Kind::String => json!("example"),
        Kind::Bytes => json!("ZXhhbXBsZQ=="),
        Kind::Enum(descriptor) => descriptor
            .values()
            .next()
            .map_or(json!(0), |value| json!(value.name())),
        Kind::Message(descriptor) => example_message(descriptor, depth + 1, ancestors),
    }
}

/// Well-known types have special JSON forms; their default instance prints a valid one.
fn well_known_example(descriptor: &MessageDescriptor) -> Value {
    serde_json::to_value(DynamicMessage::new(descriptor.clone())).unwrap_or(Value::Null)
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn locate(value: &Value, descriptor: &MessageDescriptor, path: &str) -> Option<MessageError> {
    let object = match value {
        Value::Object(object) if !is_well_known(descriptor) => object,
        _ => {
            return DynamicMessage::deserialize(descriptor.clone(), value)
                .err()
                .map(|error| MessageError::new(path, error));
        }
    };
    for (key, child) in object {
        let child_path = join(path, key);
        let Some(field) = descriptor
            .get_field_by_json_name(key)
            .or_else(|| descriptor.get_field_by_name(key))
        else {
            return Some(MessageError::new(&child_path, "unknown field"));
        };
        if let Some(error) = locate_field(&field, key, child, descriptor, &child_path) {
            return Some(error);
        }
    }
    None
}

fn locate_field(
    field: &FieldDescriptor,
    key: &str,
    child: &Value,
    parent: &MessageDescriptor,
    path: &str,
) -> Option<MessageError> {
    let nested = match field.kind() {
        Kind::Message(message) if field.is_map() => {
            match (message.map_entry_value_field().kind(), child) {
                (Kind::Message(value_type), Value::Object(entries)) => {
                    return entries.iter().find_map(|(entry_key, entry)| {
                        locate(entry, &value_type, &format!("{path}[{entry_key:?}]"))
                    });
                }
                _ => None,
            }
        }
        Kind::Message(message) => Some(message),
        _ => None,
    };
    match (nested, child) {
        (Some(message), Value::Array(items)) if field.is_list() => items
            .iter()
            .enumerate()
            .find_map(|(index, item)| locate(item, &message, &format!("{path}[{index}]"))),
        (Some(message), Value::Object(_)) if !field.is_list() => locate(child, &message, path),
        _ => {
            let single = json!({ key: child });
            DynamicMessage::deserialize(parent.clone(), &single)
                .err()
                .map(|error| MessageError::new(path, error))
        }
    }
}

#[cfg(test)]
#[path = "message_json_tests.rs"]
mod tests;
