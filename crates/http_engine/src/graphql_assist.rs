//! Schema-aware editing help for a GraphQL document (REQ-GQL-02): [`completions`]
//! and [`hover`] at a cursor, and [`validate`] for the whole document. All three are
//! pure functions over a [`GraphQlSchema`] and the document text.
//!
//! A document being typed is rarely parseable, so completion and hover read the text
//! before the cursor with [`graphql`](crate::graphql)'s token scanner and track which
//! selection set or argument list the cursor sits in. Validation needs a complete
//! document and parses it with `graphql-parser`.

use std::ops::Range;
use std::sync::LazyLock;

use graphql_parser::Pos;
use graphql_parser::query::{
    Definition, Document, OperationDefinition, Selection, SelectionSet, TypeCondition, Value,
};

use crate::graphql::{Token, Tokens};
use crate::graphql_schema::{Field, GraphQlSchema, InputValue, SchemaType, TypeKind, TypeRef};

#[cfg(test)]
#[path = "graphql_assist_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_assist_meta_tests.rs"]
mod meta_tests;

/// What a completion inserts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Field,
    Argument,
    EnumValue,
    /// A type name after `on` (a fragment's type condition).
    Type,
}

/// One completion offered at the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub label: String,
    pub kind: CompletionKind,
    /// The field's or argument's type in GraphQL syntax (`[Country!]!`); `None` for enum
    /// values and types.
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub deprecated: bool,
}

/// The completions at a cursor and the byte range of the partly typed name they replace
/// (empty at the cursor when nothing is typed yet).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completions {
    pub items: Vec<Completion>,
    pub replace: Range<usize>,
}

/// Documentation for the name under the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Hover {
    /// The byte range of the hovered name.
    pub range: Range<usize>,
    /// The signature (`name: Type`, or the type's name) then the description, if any.
    pub contents: String,
}

/// A validation error, at a one-based line and column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

/// The completions for `cursor` (a byte offset into `document`), filtered by the name
/// typed so far. A cursor off a character boundary gets none.
pub fn completions(schema: &GraphQlSchema, document: &str, cursor: usize) -> Completions {
    let Some(prefix) = document.get(..cursor) else {
        return Completions::default();
    };
    let start = name_start(prefix);
    let typed = prefix.get(start..).unwrap_or("");
    let walk = Walk::over(schema, prefix.get(..start).unwrap_or(""));
    let items = match walk.position() {
        Position::TypeCondition { parent } => type_conditions(schema, parent.as_deref()),
        Position::Selection { parent } => named(schema, parent.as_deref())
            .map(|ty| {
                ty.fields
                    .iter()
                    // Offered once `_` is typed, so it doesn't crowd every field list.
                    .chain(
                        field_of(schema, parent.as_deref(), Some(TYPENAME))
                            .filter(|_| typed.starts_with('_')),
                    )
                    .map(field_completion)
                    .collect()
            })
            .unwrap_or_default(),
        Position::ArgumentName { parent, field } => {
            field_of(schema, parent.as_deref(), field.as_deref())
                .map(|field| field.args.iter().map(argument_completion).collect())
                .unwrap_or_default()
        }
        Position::ArgumentValue {
            parent,
            field,
            argument,
        } => argument_of(schema, parent.as_deref(), field.as_deref(), &argument)
            .and_then(|argument| named(schema, argument.ty.named_type()))
            .filter(|ty| ty.kind == TypeKind::Enum)
            .map(|ty| {
                ty.enum_values
                    .iter()
                    .map(|value| Completion {
                        label: value.name.clone(),
                        kind: CompletionKind::EnumValue,
                        detail: None,
                        documentation: value.description.clone(),
                        deprecated: value.deprecation.is_some(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Position::Elsewhere => Vec::new(),
    };
    Completions {
        items: items
            .into_iter()
            .filter(|item: &Completion| item.label.starts_with(typed))
            .collect(),
        replace: start..cursor,
    }
}

/// The documentation for the field, argument, enum value or type condition under
/// `cursor`, if the schema knows it.
pub fn hover(schema: &GraphQlSchema, document: &str, cursor: usize) -> Option<Hover> {
    let before = document.get(..cursor)?;
    let after = document.get(cursor..)?;
    let start = name_start(before);
    let end = cursor
        + after
            .find(|c: char| !is_name_char(c))
            .unwrap_or(after.len());
    let name = document.get(start..end).filter(|name| !name.is_empty())?;
    let walk = Walk::over(schema, document.get(..start)?);
    let contents = match walk.position() {
        Position::TypeCondition { .. } => type_docs(named(schema, Some(name))?),
        Position::Selection { parent } => {
            let field = field_of(schema, parent.as_deref(), Some(name))?;
            signature(&field.name, &field.ty, field.description.as_deref())
        }
        Position::ArgumentName { parent, field } => {
            let argument = argument_of(schema, parent.as_deref(), field.as_deref(), name)?;
            signature(
                &argument.name,
                &argument.ty,
                argument.description.as_deref(),
            )
        }
        Position::ArgumentValue {
            parent,
            field,
            argument,
        } => {
            let argument = argument_of(schema, parent.as_deref(), field.as_deref(), &argument)?;
            let ty = named(schema, argument.ty.named_type())?;
            let value = ty.enum_values.iter().find(|value| value.name == name)?;
            with_description(
                format!("{}.{}", ty.name.as_deref().unwrap_or("?"), value.name),
                value.description.as_deref(),
            )
        }
        Position::Elsewhere => return None,
    };
    Some(Hover {
        range: start..end,
        contents,
    })
}

/// The document's errors against `schema`: a syntax error, or every unknown field,
/// unknown argument, missing required argument and wrong enum value.
pub fn validate(schema: &GraphQlSchema, document: &str) -> Vec<Diagnostic> {
    let parsed: Document<'_, String> = match graphql_parser::parse_query(document) {
        Ok(parsed) => parsed,
        Err(error) => return vec![syntax_diagnostic(&error)],
    };
    let mut validator = Validator {
        schema,
        diagnostics: Vec::new(),
    };
    for definition in &parsed.definitions {
        match definition {
            Definition::Operation(operation) => {
                let (root, selection_set) = match operation {
                    OperationDefinition::SelectionSet(set) => (&schema.query_type, set),
                    OperationDefinition::Query(query) => (&schema.query_type, &query.selection_set),
                    OperationDefinition::Mutation(mutation) => {
                        (&schema.mutation_type, &mutation.selection_set)
                    }
                    OperationDefinition::Subscription(subscription) => {
                        (&schema.subscription_type, &subscription.selection_set)
                    }
                };
                validator.selection_set(root.as_deref(), selection_set);
            }
            Definition::Fragment(fragment) => {
                let TypeCondition::On(on) = &fragment.type_condition;
                if validator.known_type(on, fragment.position) {
                    validator.selection_set(Some(on), &fragment.selection_set);
                }
            }
        }
    }
    validator.diagnostics
}

/// The document's syntax error, if it does not parse — the check that needs no
/// schema, run alone while none is loaded.
pub fn syntax_error(document: &str) -> Option<Diagnostic> {
    graphql_parser::parse_query::<String>(document)
        .err()
        .map(|error| syntax_diagnostic(&error))
}

fn syntax_diagnostic(error: &graphql_parser::query::ParseError) -> Diagnostic {
    let message = error.to_string();
    let (line, column) = parse_error_position(&message).unwrap_or((1, 1));
    Diagnostic {
        line,
        column,
        message,
    }
}

struct Validator<'a> {
    schema: &'a GraphQlSchema,
    diagnostics: Vec<Diagnostic>,
}

impl Validator<'_> {
    fn report(&mut self, position: Pos, message: String) {
        self.diagnostics.push(Diagnostic {
            line: position.line,
            column: position.column,
            message,
        });
    }

    fn known_type(&mut self, name: &str, position: Pos) -> bool {
        if self.schema.type_named(name).is_some() {
            return true;
        }
        self.report(position, format!("Unknown type \"{name}\"."));
        false
    }

    fn selection_set(&mut self, parent: Option<&str>, set: &SelectionSet<'_, String>) {
        // Without a root type (a mutation on a schema with none) there is nothing to
        // check against; the server reports that one.
        let Some(parent) = parent else { return };
        // Introspection types (`__Schema`) are often left out of a fetched schema.
        if self.schema.type_named(parent).is_none() {
            return;
        }
        for selection in &set.items {
            match selection {
                Selection::Field(field) => {
                    let Some(definition) = field_of(self.schema, Some(parent), Some(&field.name))
                    else {
                        self.report(
                            field.position,
                            format!(
                                "Cannot query field \"{}\" on type \"{parent}\".",
                                field.name
                            ),
                        );
                        continue;
                    };
                    self.arguments(field.position, definition, &field.arguments);
                    self.selection_set(definition.ty.named_type(), &field.selection_set);
                }
                Selection::InlineFragment(fragment) => match &fragment.type_condition {
                    Some(TypeCondition::On(on)) => {
                        if self.known_type(on, fragment.position) {
                            self.selection_set(Some(on), &fragment.selection_set);
                        }
                    }
                    None => self.selection_set(Some(parent), &fragment.selection_set),
                },
                // A named fragment is checked once, at its definition.
                Selection::FragmentSpread(_) => {}
            }
        }
    }

    fn arguments(&mut self, position: Pos, field: &Field, given: &[(String, Value<'_, String>)]) {
        for (name, value) in given {
            let Some(argument) = field.args.iter().find(|argument| &argument.name == name) else {
                self.report(
                    position,
                    format!("Unknown argument \"{name}\" on field \"{}\".", field.name),
                );
                continue;
            };
            let enum_type =
                named(self.schema, argument.ty.named_type()).filter(|ty| ty.kind == TypeKind::Enum);
            if let Some(enum_type) = enum_type {
                self.enum_value(position, &argument.name, enum_type, value);
            }
        }
        for argument in &field.args {
            let required =
                argument.ty.kind == TypeKind::NonNull && argument.default_value.is_none();
            if required && !given.iter().any(|(name, _)| name == &argument.name) {
                self.report(
                    position,
                    format!(
                        "Field \"{}\" argument \"{}\" of type \"{}\" is required but not provided.",
                        field.name, argument.name, argument.ty
                    ),
                );
            }
        }
    }

    fn enum_value(
        &mut self,
        position: Pos,
        argument: &str,
        enum_type: &SchemaType,
        value: &Value<'_, String>,
    ) {
        match value {
            Value::Enum(name) => {
                if !enum_type
                    .enum_values
                    .iter()
                    .any(|value| &value.name == name)
                {
                    self.report(
                        position,
                        format!(
                            "Value \"{name}\" does not exist in \"{}\" enum (argument \"{argument}\").",
                            enum_type.name.as_deref().unwrap_or("?")
                        ),
                    );
                }
            }
            Value::List(values) => {
                for value in values {
                    self.enum_value(position, argument, enum_type, value);
                }
            }
            // Variables, `null` and literals of other kinds are not enum-value mistakes.
            _ => {}
        }
    }
}

/// `"… Parse error at 3:7 …"` → `(3, 7)`.
fn parse_error_position(message: &str) -> Option<(usize, usize)> {
    let after = message.split(" at ").nth(1)?;
    let (line, rest) = after.split_once(':')?;
    let column: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((line.trim().parse().ok()?, column.parse().ok()?))
}

/// Where the cursor sits, as far as completion and hover care.
#[derive(Debug)]
enum Position {
    /// After `on`: a fragment's type condition. `parent` is the enclosing selection's
    /// type for an inline fragment.
    TypeCondition {
        parent: Option<String>,
    },
    Selection {
        parent: Option<String>,
    },
    ArgumentName {
        parent: Option<String>,
        field: Option<String>,
    },
    ArgumentValue {
        parent: Option<String>,
        field: Option<String>,
        argument: String,
    },
    Elsewhere,
}

/// One open `{` or `(` of the text walked so far.
enum Frame {
    Selection {
        ty: Option<String>,
        /// The type the next `{` selects into: the last field's, or a type condition.
        next: Option<String>,
        /// The last field read, whose arguments a `(` opens.
        field: Option<String>,
    },
    Arguments {
        parent: Option<String>,
        field: Option<String>,
        argument: Option<String>,
        awaiting_value: bool,
    },
    /// Variable definitions, directive arguments, object and list values.
    Other,
}

/// The last token read.
#[derive(Clone, Copy, PartialEq)]
enum Previous<'a> {
    None,
    Name(&'a str),
    Punctuation(char),
    Bracket,
}

/// The state after scanning a document prefix with [`Tokens`].
struct Walk<'a> {
    frames: Vec<Frame>,
    /// At top level: the type the next top-level `{` selects into.
    pending_root: Option<String>,
    previous: Previous<'a>,
}

impl<'a> Walk<'a> {
    fn over(schema: &GraphQlSchema, text: &'a str) -> Self {
        let mut walk = Walk {
            frames: Vec::new(),
            pending_root: None,
            previous: Previous::None,
        };
        let mut tokens = Tokens::new(text);
        while let Some(token) = tokens.next() {
            // Every token but a name ends at its last character, which tells `{` from `(`.
            let last = tokens
                .position
                .checked_sub(1)
                .and_then(|at| text.get(at..))
                .and_then(|rest| rest.chars().next())
                .unwrap_or(' ');
            walk.previous = match token {
                Token::Name(name) => {
                    walk.name(schema, name);
                    Previous::Name(name)
                }
                Token::Open => {
                    walk.open(schema, last);
                    Previous::Bracket
                }
                Token::Close => {
                    walk.frames.pop();
                    if walk.frames.is_empty() && last == '}' {
                        walk.pending_root = None;
                    }
                    Previous::Bracket
                }
                Token::Other => {
                    walk.punctuation(last);
                    Previous::Punctuation(last)
                }
            };
        }
        walk
    }

    fn after_on(&self) -> bool {
        self.previous == Previous::Name("on")
    }

    /// A name after `$` or `@` is a variable or a directive, not a field or argument.
    fn after_sigil(&self) -> bool {
        matches!(self.previous, Previous::Punctuation('$' | '@'))
    }

    fn name(&mut self, schema: &GraphQlSchema, name: &str) {
        let after_on = self.after_on();
        let after_sigil = self.after_sigil();
        match self.frames.last_mut() {
            None => {
                let root = match name {
                    "query" => Some(&schema.query_type),
                    "mutation" => Some(&schema.mutation_type),
                    "subscription" => Some(&schema.subscription_type),
                    _ => None,
                };
                if let Some(root) = root {
                    self.pending_root = root.clone();
                } else if after_on {
                    self.pending_root = Some(name.to_string());
                }
            }
            Some(Frame::Selection { ty, next, field }) => {
                if after_sigil {
                    *field = None;
                } else if after_on {
                    *next = Some(name.to_string());
                    *field = None;
                } else if name == "on" && self.previous == Previous::Punctuation('.') {
                    *field = None;
                } else {
                    *next = field_of(schema, ty.as_deref(), Some(name))
                        .and_then(|field| field.ty.named_type())
                        .map(str::to_string);
                    *field = Some(name.to_string());
                }
            }
            Some(Frame::Arguments {
                argument,
                awaiting_value,
                ..
            }) => {
                if *awaiting_value {
                    *awaiting_value = false;
                } else if !after_sigil {
                    *argument = Some(name.to_string());
                }
            }
            Some(Frame::Other) => {}
        }
    }

    fn open(&mut self, schema: &GraphQlSchema, bracket: char) {
        let after_directive = matches!(self.previous, Previous::Name(_))
            && self
                .frames
                .last()
                .is_some_and(|frame| matches!(frame, Frame::Selection { field: None, .. }));
        let frame = match (self.frames.last_mut(), bracket) {
            (None, '{') => Frame::Selection {
                ty: self
                    .pending_root
                    .clone()
                    .or_else(|| schema.query_type.clone()),
                next: None,
                field: None,
            },
            (Some(Frame::Selection { next, .. }), '{') => Frame::Selection {
                ty: next.take(),
                next: None,
                field: None,
            },
            (Some(Frame::Selection { ty, field, .. }), '(') if !after_directive => {
                Frame::Arguments {
                    parent: ty.clone(),
                    field: field.clone(),
                    argument: None,
                    awaiting_value: false,
                }
            }
            (Some(Frame::Arguments { awaiting_value, .. }), _) => {
                *awaiting_value = false;
                Frame::Other
            }
            _ => Frame::Other,
        };
        self.frames.push(frame);
    }

    fn punctuation(&mut self, character: char) {
        if let Some(Frame::Arguments {
            argument,
            awaiting_value,
            ..
        }) = self.frames.last_mut()
        {
            match character {
                ':' => *awaiting_value = argument.is_some(),
                // `$` starts a variable value; the name after it is the value.
                '$' => {}
                _ => *awaiting_value = false,
            }
        }
    }

    fn position(&self) -> Position {
        match self.frames.last() {
            None if self.after_on() => Position::TypeCondition { parent: None },
            None | Some(Frame::Other) => Position::Elsewhere,
            Some(Frame::Selection { ty, .. }) if self.after_on() => {
                Position::TypeCondition { parent: ty.clone() }
            }
            Some(Frame::Selection { .. }) if self.after_sigil() => Position::Elsewhere,
            Some(Frame::Selection { ty, .. }) => Position::Selection { parent: ty.clone() },
            Some(Frame::Arguments {
                parent,
                field,
                argument: Some(argument),
                awaiting_value: true,
            }) => Position::ArgumentValue {
                parent: parent.clone(),
                field: field.clone(),
                argument: argument.clone(),
            },
            Some(Frame::Arguments { .. }) if self.after_sigil() => Position::Elsewhere,
            Some(Frame::Arguments { parent, field, .. }) => Position::ArgumentName {
                parent: parent.clone(),
                field: field.clone(),
            },
        }
    }
}

fn is_name_char(character: char) -> bool {
    character == '_' || character.is_ascii_alphanumeric()
}

/// Where the name ending at the end of `text` starts.
fn name_start(text: &str) -> usize {
    text.rfind(|c: char| !is_name_char(c))
        .map_or(0, |at| at + 1)
}

fn named<'s>(schema: &'s GraphQlSchema, name: Option<&str>) -> Option<&'s SchemaType> {
    schema.type_named(name?)
}

fn field_of<'s>(
    schema: &'s GraphQlSchema,
    parent: Option<&str>,
    field: Option<&str>,
) -> Option<&'s Field> {
    let field = field?;
    let parent = named(schema, parent)?;
    if field.starts_with("__") {
        return meta_field(schema, parent, field);
    }
    parent
        .fields
        .iter()
        .find(|candidate| candidate.name == field)
}

const TYPENAME: &str = "__typename";

/// The introspection meta-fields every schema has implicitly: `__typename` on every
/// object, interface and union; `__schema` and `__type` on the query root only.
fn meta_field<'s>(schema: &GraphQlSchema, parent: &SchemaType, field: &str) -> Option<&'s Field> {
    static META_FIELDS: LazyLock<[Field; 3]> = LazyLock::new(|| {
        let named_ref = |kind, name: &str| TypeRef {
            kind,
            name: Some(name.to_string()),
            of_type: None,
        };
        let non_null = |inner| TypeRef {
            kind: TypeKind::NonNull,
            name: None,
            of_type: Some(Box::new(inner)),
        };
        [
            Field {
                name: TYPENAME.to_string(),
                description: Some(
                    "The name of the object type this value has at run time.".to_string(),
                ),
                args: Vec::new(),
                ty: non_null(named_ref(TypeKind::Scalar, "String")),
                deprecation: None,
            },
            Field {
                name: "__schema".to_string(),
                description: Some("Introspection: the schema of this service.".to_string()),
                args: Vec::new(),
                ty: non_null(named_ref(TypeKind::Object, "__Schema")),
                deprecation: None,
            },
            Field {
                name: "__type".to_string(),
                description: Some("Introspection: the type with the given name.".to_string()),
                args: vec![InputValue {
                    name: "name".to_string(),
                    description: None,
                    ty: non_null(named_ref(TypeKind::Scalar, "String")),
                    default_value: None,
                }],
                ty: named_ref(TypeKind::Object, "__Type"),
                deprecation: None,
            },
        ]
    });
    let allowed = if field == TYPENAME {
        matches!(
            parent.kind,
            TypeKind::Object | TypeKind::Interface | TypeKind::Union
        )
    } else {
        parent.name.is_some() && parent.name == schema.query_type
    };
    if !allowed {
        return None;
    }
    META_FIELDS.iter().find(|candidate| candidate.name == field)
}

fn argument_of<'s>(
    schema: &'s GraphQlSchema,
    parent: Option<&str>,
    field: Option<&str>,
    argument: &str,
) -> Option<&'s InputValue> {
    field_of(schema, parent, field)?
        .args
        .iter()
        .find(|candidate| candidate.name == argument)
}

fn field_completion(field: &Field) -> Completion {
    Completion {
        label: field.name.clone(),
        kind: CompletionKind::Field,
        detail: Some(field.ty.to_string()),
        documentation: field.description.clone(),
        deprecated: field.deprecation.is_some(),
    }
}

fn argument_completion(argument: &InputValue) -> Completion {
    Completion {
        label: argument.name.clone(),
        kind: CompletionKind::Argument,
        detail: Some(argument.ty.to_string()),
        documentation: argument.description.clone(),
        deprecated: false,
    }
}

/// The types a fragment may be on: inside an abstract type, that type and its possible
/// types; elsewhere every object, interface and union.
fn type_conditions(schema: &GraphQlSchema, parent: Option<&str>) -> Vec<Completion> {
    let abstract_parent =
        named(schema, parent).filter(|ty| matches!(ty.kind, TypeKind::Interface | TypeKind::Union));
    let names: Vec<&str> = match abstract_parent {
        Some(parent) => parent
            .name
            .as_deref()
            .into_iter()
            .chain(
                parent
                    .possible_types
                    .iter()
                    .filter_map(|ty| ty.name.as_deref()),
            )
            .collect(),
        None => schema
            .types
            .iter()
            .filter(|ty| {
                matches!(
                    ty.kind,
                    TypeKind::Object | TypeKind::Interface | TypeKind::Union
                )
            })
            .filter_map(|ty| ty.name.as_deref())
            .filter(|name| !name.starts_with("__"))
            .collect(),
    };
    names
        .into_iter()
        .map(|name| Completion {
            label: name.to_string(),
            kind: CompletionKind::Type,
            detail: None,
            documentation: schema
                .type_named(name)
                .and_then(|ty| ty.description.clone()),
            deprecated: false,
        })
        .collect()
}

fn signature(name: &str, ty: &TypeRef, description: Option<&str>) -> String {
    with_description(format!("{name}: {ty}"), description)
}

fn type_docs(ty: &SchemaType) -> String {
    with_description(
        ty.name.clone().unwrap_or_default(),
        ty.description.as_deref(),
    )
}

fn with_description(head: String, description: Option<&str>) -> String {
    match description.filter(|text| !text.trim().is_empty()) {
        Some(text) => format!("{head}\n\n{text}"),
        None => head,
    }
}
