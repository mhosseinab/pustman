//! A message type as a field table (REQ-GRPC-02's Definition panel): each field's name,
//! type, number and label. Nested messages are listed one level at a time.

use prost_reflect::{Cardinality, FieldDescriptor, Kind, MessageDescriptor, Syntax};

/// Nested messages expand at most this deep (the root message counts as one), so a long
/// chain of distinct types stops; a type that contains itself stops at its first repeat.
pub const MAX_DEPTH: usize = 8;

/// One message type's top-level fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageShape {
    /// The fully qualified message name, e.g. `orders.v1.ListOrdersRequest`.
    pub full_name: String,
    pub fields: Vec<FieldShape>,
}

/// What a field's type is, so the view knows which names are expandable links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldType {
    Scalar,
    /// A message type, by its fully qualified name.
    Message(String),
    /// An enum type with its values in declaration order.
    Enum {
        full_name: String,
        values: Vec<(String, i32)>,
    },
}

/// Why a message field's children are not offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The field's message type is one of its ancestors.
    Recursive,
    /// The field sits at [`MAX_DEPTH`].
    DepthLimit,
}

/// One field row. Children are not built here: a shared sub-message would otherwise be
/// built once per path reaching it, which explodes on fan-out schemas.
/// [`field_children`] builds one level when the row is expanded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldShape {
    pub name: String,
    /// The type as written in a `.proto` file, short names for messages and enums:
    /// `string`, `OrderFilter`, `map<string, Item>`.
    pub type_name: String,
    pub field_type: FieldType,
    pub number: u32,
    /// `repeated`, `map`, `optional`, `required`, `oneof <name>`, or empty for a plain
    /// proto3 field.
    pub label: String,
    /// The message [`field_children`] lists for this row (a map's value message) when it
    /// has fields and no [`Stop`] applies. Well-known types are not expanded.
    pub expands_to: Option<MessageDescriptor>,
    pub stop: Option<Stop>,
}

/// The field table of `descriptor`, one level deep.
pub fn message_shape(descriptor: &MessageDescriptor) -> MessageShape {
    MessageShape {
        full_name: descriptor.full_name().to_string(),
        fields: field_children(descriptor, &[descriptor.full_name().to_string()]),
    }
}

/// The fields of `message`, reached through `ancestors`: fully qualified names from the
/// root down to and including `message`.
pub fn field_children(message: &MessageDescriptor, ancestors: &[String]) -> Vec<FieldShape> {
    message
        .fields()
        .map(|field| field_shape(&field, ancestors))
        .collect()
}

/// The last segment of a fully qualified name.
pub fn short_type_name(full_name: &str) -> &str {
    full_name.rsplit('.').next().unwrap_or(full_name)
}

fn field_shape(field: &FieldDescriptor, ancestors: &[String]) -> FieldShape {
    // A map's value carries the type the user cares about.
    let value_kind = match field.kind() {
        Kind::Message(entry) if field.is_map() => entry.map_entry_value_field().kind(),
        kind => kind,
    };
    let type_name = if field.is_map()
        && let Kind::Message(entry) = field.kind()
    {
        format!(
            "map<{}, {}>",
            kind_name(&entry.map_entry_key_field().kind()),
            kind_name(&value_kind)
        )
    } else {
        kind_name(&value_kind)
    };
    let field_type = match &value_kind {
        Kind::Message(message) => FieldType::Message(message.full_name().to_string()),
        Kind::Enum(descriptor) => FieldType::Enum {
            full_name: descriptor.full_name().to_string(),
            values: descriptor
                .values()
                .map(|value| (value.name().to_string(), value.number()))
                .collect(),
        },
        _ => FieldType::Scalar,
    };
    let mut stop = None;
    let mut expands_to = None;
    if let Kind::Message(message) = &value_kind
        && !message.full_name().starts_with("google.protobuf.")
        && message.fields().len() > 0
    {
        if ancestors.iter().any(|name| name == message.full_name()) {
            stop = Some(Stop::Recursive);
        } else if ancestors.len() >= MAX_DEPTH {
            stop = Some(Stop::DepthLimit);
        } else {
            expands_to = Some(message.clone());
        }
    }
    FieldShape {
        name: field.name().to_string(),
        type_name,
        field_type,
        number: field.number(),
        label: label(field),
        expands_to,
        stop,
    }
}

fn label(field: &FieldDescriptor) -> String {
    if field.is_map() {
        return String::from("map");
    }
    if let Some(oneof) = field.containing_oneof() {
        return if oneof.is_synthetic() {
            String::from("optional")
        } else {
            format!("oneof {}", oneof.name())
        };
    }
    match field.cardinality() {
        Cardinality::Repeated => String::from("repeated"),
        Cardinality::Required => String::from("required"),
        Cardinality::Optional if field.parent_file().syntax() == Syntax::Proto2 => {
            String::from("optional")
        }
        Cardinality::Optional => String::new(),
    }
}

fn kind_name(kind: &Kind) -> String {
    let name = match kind {
        Kind::Double => "double",
        Kind::Float => "float",
        Kind::Int32 => "int32",
        Kind::Int64 => "int64",
        Kind::Uint32 => "uint32",
        Kind::Uint64 => "uint64",
        Kind::Sint32 => "sint32",
        Kind::Sint64 => "sint64",
        Kind::Fixed32 => "fixed32",
        Kind::Fixed64 => "fixed64",
        Kind::Sfixed32 => "sfixed32",
        Kind::Sfixed64 => "sfixed64",
        Kind::Bool => "bool",
        Kind::String => "string",
        Kind::Bytes => "bytes",
        // Well-known types keep their package, as `google.protobuf.Timestamp` reads better.
        Kind::Message(message) if message.full_name().starts_with("google.protobuf.") => {
            return message.full_name().to_string();
        }
        Kind::Message(message) => return short_type_name(message.full_name()).to_string(),
        Kind::Enum(descriptor) => return short_type_name(descriptor.full_name()).to_string(),
    };
    name.to_string()
}

#[cfg(test)]
#[path = "message_shape_tests.rs"]
mod tests;
