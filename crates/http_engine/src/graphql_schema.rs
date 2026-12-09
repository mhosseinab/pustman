//! GraphQL schema introspection (REQ-GQL-02): [`introspect`] sends the standard
//! introspection query through [`HttpClient::send_graphql`] — so the request's auth,
//! headers, proxy, certificates, history and redaction all apply — and parses the answer
//! into a [`GraphQlSchema`].
//!
//! The introspection JSON is plain JSON, read with our own serde types: `null` lists
//! (a scalar's `fields`) read as empty, and a deprecation is one `Option` holding its
//! reason, so "deprecated" can never disagree with "has a reason".

use std::fmt;

use gpui::{AppContext, Context, Task};
use serde::{Deserialize, Deserializer};

use crate::graphql::{GraphQlError, GraphQlSendInput};
use crate::pipeline::PipelineError;
use crate::response::ResponseBody;
use crate::{HttpClient, SendOutcome, SendOwner};

#[cfg(test)]
#[path = "graphql_schema_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_schema_raw_tests.rs"]
mod graphql_schema_raw;

/// The largest introspection answer read (20 MB): a schema is a few MB at most, and a
/// bigger answer is refused before it is parsed into memory.
pub const INTROSPECTION_LIMIT: u64 = 20 * 1024 * 1024;

/// The operation name the introspection query is sent under.
pub const INTROSPECTION_OPERATION: &str = "IntrospectionQuery";

/// The standard introspection query (graphql-js `getIntrospectionQuery`'s shape, with
/// deprecated fields and enum values included).
pub const INTROSPECTION_QUERY: &str = "query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types { ...FullType }
    directives { name description locations args { ...InputValue } }
  }
}

fragment FullType on __Type {
  kind
  name
  description
  fields(includeDeprecated: true) {
    name
    description
    args { ...InputValue }
    type { ...TypeRef }
    isDeprecated
    deprecationReason
  }
  inputFields { ...InputValue }
  interfaces { ...TypeRef }
  enumValues(includeDeprecated: true) { name description isDeprecated deprecationReason }
  possibleTypes { ...TypeRef }
}

fragment InputValue on __InputValue {
  name
  description
  type { ...TypeRef }
  defaultValue
}

fragment TypeRef on __Type {
  kind
  name
  ofType {
    kind
    name
    ofType {
      kind
      name
      ofType {
        kind
        name
        ofType {
          kind
          name
          ofType {
            kind
            name
            ofType {
              kind
              name
              ofType { kind name }
            }
          }
        }
      }
    }
  }
}
";

/// Why introspection produced no schema. Every message suggests what to do next.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum IntrospectionError {
    /// The request could not be built from the editor's fields.
    #[error(transparent)]
    Request(#[from] GraphQlError),
    /// The send failed: variables, auth or the transport.
    #[error(transparent)]
    Send(#[from] PipelineError),
    /// The server answered with GraphQL `errors` and no schema: introspection is
    /// disabled or not allowed for these credentials. `message` is the server's own.
    #[error(
        "The server refused introspection: {message}. Check the request's auth, or load a schema file instead."
    )]
    Disabled { message: String },
    /// The answer is not an introspection result (not JSON, or JSON of another shape).
    #[error(
        "The server's answer is not a GraphQL schema ({reason}). Check the URL points at the GraphQL endpoint."
    )]
    Unreadable { reason: String },
    /// The answer is over [`INTROSPECTION_LIMIT`].
    #[error("The schema is too large to load ({size} bytes; the limit is 20 MB).")]
    TooLarge { size: u64 },
}

/// A schema as introspection describes it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphQlSchema {
    #[serde(default, deserialize_with = "type_name")]
    pub query_type: Option<String>,
    #[serde(default, deserialize_with = "type_name")]
    pub mutation_type: Option<String>,
    #[serde(default, deserialize_with = "type_name")]
    pub subscription_type: Option<String>,
    #[serde(default, deserialize_with = "list")]
    pub types: Vec<SchemaType>,
}

impl GraphQlSchema {
    /// The named type, if the schema has it.
    pub fn type_named(&self, name: &str) -> Option<&SchemaType> {
        self.types
            .iter()
            .find(|ty| ty.name.as_deref() == Some(name))
    }
}

/// `__TypeKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TypeKind {
    Scalar,
    Object,
    Interface,
    Union,
    Enum,
    InputObject,
    List,
    NonNull,
}

/// One named type of the schema.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaType {
    pub kind: TypeKind,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "list")]
    pub fields: Vec<Field>,
    #[serde(default, deserialize_with = "list")]
    pub input_fields: Vec<InputValue>,
    #[serde(default, deserialize_with = "list")]
    pub interfaces: Vec<TypeRef>,
    #[serde(default, deserialize_with = "list")]
    pub enum_values: Vec<EnumValue>,
    #[serde(default, deserialize_with = "list")]
    pub possible_types: Vec<TypeRef>,
}

/// A field of an object or interface type.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "WireField")]
pub struct Field {
    pub name: String,
    pub description: Option<String>,
    pub args: Vec<InputValue>,
    pub ty: TypeRef,
    /// `Some(reason)` when the field is deprecated; the reason is empty when the server
    /// gave none.
    pub deprecation: Option<String>,
}

/// An argument or input-object field.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputValue {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub ty: TypeRef,
    /// The default as GraphQL source text (`"false"`, `"\"en\""`).
    #[serde(default)]
    pub default_value: Option<String>,
}

/// A value of an enum type.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "WireEnumValue")]
pub struct EnumValue {
    pub name: String,
    pub description: Option<String>,
    /// As [`Field::deprecation`].
    pub deprecation: Option<String>,
}

/// A reference to a type, wrapped in lists and non-nulls.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeRef {
    pub kind: TypeKind,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub of_type: Option<Box<TypeRef>>,
}

impl TypeRef {
    /// The named type under its lists and non-nulls.
    pub fn named_type(&self) -> Option<&str> {
        let mut ty = self;
        while let Some(inner) = &ty.of_type {
            ty = inner;
        }
        ty.name.as_deref()
    }
}

impl fmt::Display for TypeRef {
    /// GraphQL type syntax: `[Country!]!`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.kind, &self.of_type) {
            (TypeKind::NonNull, Some(inner)) => write!(f, "{inner}!"),
            (TypeKind::List, Some(inner)) => write!(f, "[{inner}]"),
            _ => f.write_str(self.name.as_deref().unwrap_or("?")),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireField {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, deserialize_with = "list")]
    args: Vec<InputValue>,
    #[serde(rename = "type")]
    ty: TypeRef,
    #[serde(default)]
    is_deprecated: bool,
    #[serde(default)]
    deprecation_reason: Option<String>,
}

impl From<WireField> for Field {
    fn from(wire: WireField) -> Self {
        Self {
            name: wire.name,
            description: wire.description,
            args: wire.args,
            ty: wire.ty,
            deprecation: deprecation(wire.is_deprecated, wire.deprecation_reason),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireEnumValue {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    is_deprecated: bool,
    #[serde(default)]
    deprecation_reason: Option<String>,
}

impl From<WireEnumValue> for EnumValue {
    fn from(wire: WireEnumValue) -> Self {
        Self {
            name: wire.name,
            description: wire.description,
            deprecation: deprecation(wire.is_deprecated, wire.deprecation_reason),
        }
    }
}

fn deprecation(is_deprecated: bool, reason: Option<String>) -> Option<String> {
    is_deprecated.then(|| reason.unwrap_or_default())
}

/// A list the server may send as `null`.
fn list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// `{ "name": "Query" }` or `null`.
fn type_name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    Ok(Option::<Named>::deserialize(deserializer)?.map(|named| named.name))
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    data: Option<Data>,
    #[serde(default, deserialize_with = "list")]
    errors: Vec<ServerError>,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "__schema", default)]
    schema: Option<GraphQlSchema>,
}

#[derive(Deserialize)]
struct ServerError {
    #[serde(default)]
    message: String,
}

/// Parse an introspection answer: a schema, the server's refusal, or junk.
pub fn parse_introspection(bytes: &[u8]) -> Result<GraphQlSchema, IntrospectionError> {
    let envelope: Envelope =
        serde_json::from_slice(bytes).map_err(|error| IntrospectionError::Unreadable {
            reason: error.to_string(),
        })?;
    if let Some(schema) = envelope.data.and_then(|data| data.schema) {
        return Ok(schema);
    }
    if envelope.errors.is_empty() {
        return Err(IntrospectionError::Unreadable {
            reason: "no `data.__schema` in the answer".to_string(),
        });
    }
    let message = envelope
        .errors
        .iter()
        .map(|error| error.message.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    Err(IntrospectionError::Disabled { message })
}

/// Read the whole body, refusing one over [`INTROSPECTION_LIMIT`] before reading it.
fn body_bytes(body: ResponseBody) -> Result<Vec<u8>, IntrospectionError> {
    let too_large = |size: u64| size > INTROSPECTION_LIMIT;
    let unreadable = |error: std::io::Error| IntrospectionError::Unreadable {
        reason: error.to_string(),
    };
    match body {
        ResponseBody::Bytes(bytes) => {
            let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            if too_large(size) {
                return Err(IntrospectionError::TooLarge { size });
            }
            Ok(bytes)
        }
        ResponseBody::File { path, .. } => {
            let size = std::fs::metadata(&path).map_err(unreadable)?.len();
            if too_large(size) {
                return Err(IntrospectionError::TooLarge { size });
            }
            std::fs::read(&path).map_err(unreadable)
        }
        ResponseBody::Spilled {
            prefix,
            file,
            total_len,
        } => {
            if too_large(total_len) {
                return Err(IntrospectionError::TooLarge { size: total_len });
            }
            let mut bytes = prefix;
            bytes.extend(std::fs::read(file.path()).map_err(unreadable)?);
            Ok(bytes)
        }
        ResponseBody::EventStream(_) => Err(IntrospectionError::Unreadable {
            reason: "the server answered with an event stream".to_string(),
        }),
    }
}

/// A schema answer as both the parsed [`GraphQlSchema`] and the exact JSON bytes it was
/// parsed from — what a schema cache stores, so a later read re-parses the server's own
/// answer rather than a re-serialisation of ours.
pub struct Introspection {
    pub schema: GraphQlSchema,
    pub raw: Vec<u8>,
}

/// Introspect the schema behind `input`'s endpoint: its URL, headers, auth and settings
/// are kept, its query, variables and operation name are replaced by
/// [`INTROSPECTION_QUERY`]. The send is `owner`'s like any other, so it replaces that
/// owner's send in flight, and dropping the task cancels it.
pub fn introspect(
    client: &mut HttpClient,
    owner: SendOwner,
    input: GraphQlSendInput,
    installation_key: Option<String>,
    cx: &mut Context<HttpClient>,
) -> Task<Result<GraphQlSchema, IntrospectionError>> {
    let task = introspect_with_raw(client, owner, input, installation_key, cx);
    cx.background_spawn(async move { task.await.map(|introspection| introspection.schema) })
}

/// [`introspect`], keeping the raw introspection JSON next to the parsed schema. The
/// body goes through the same [`body_bytes`] reader, so the size limit and the spilled
/// and on-disk bodies behave identically.
pub fn introspect_with_raw(
    client: &mut HttpClient,
    owner: SendOwner,
    input: GraphQlSendInput,
    installation_key: Option<String>,
    cx: &mut Context<HttpClient>,
) -> Task<Result<Introspection, IntrospectionError>> {
    let task = introspect_recorded(client, owner, input, installation_key, cx);
    cx.background_spawn(async move { task.await.result })
}

/// An introspection's result, with the exchange behind it when the server answered —
/// what the Console records, so a fetch that fails on the answer can be debugged.
pub struct RecordedIntrospection {
    pub outcome: Option<SendOutcome>,
    pub result: Result<Introspection, IntrospectionError>,
}

/// [`introspect_with_raw`], also handing back the send's outcome whenever there is one,
/// whether or not the answer is a schema.
pub fn introspect_recorded(
    client: &mut HttpClient,
    owner: SendOwner,
    mut input: GraphQlSendInput,
    installation_key: Option<String>,
    cx: &mut Context<HttpClient>,
) -> Task<RecordedIntrospection> {
    input.request.query = INTROSPECTION_QUERY.to_string();
    input.request.variables = String::new();
    input.request.operation_name = Some(INTROSPECTION_OPERATION.to_string());
    let send = match client.send_graphql(owner, input, installation_key, cx) {
        Ok(send) => send,
        Err(error) => {
            return Task::ready(RecordedIntrospection {
                outcome: None,
                result: Err(error.into()),
            });
        }
    };
    cx.background_spawn(async move {
        let outcome = match send.await {
            Ok(outcome) => outcome,
            Err(error) => {
                return RecordedIntrospection {
                    outcome: None,
                    result: Err(error.into()),
                };
            }
        };
        let result = body_bytes(outcome.response.body.clone()).and_then(|raw| {
            let schema = parse_introspection(&raw)?;
            Ok(Introspection { schema, raw })
        });
        RecordedIntrospection {
            outcome: Some(outcome),
            result,
        }
    })
}
