//! The query builder's selection model (REQ-GQL-03): [`selected_paths`] reads
//! which schema paths a query selects, and [`toggle`] ticks or unticks one path back
//! into the query text and the Variables JSON. Both are pure functions.
//!
//! Every change is a byte-range edit of the text the user wrote, never a re-print of a
//! parsed document: comments, formatting, the caret's neighbourhood and `{{variable}}`
//! placeholders all survive. A query `graphql-parser` cannot read is an error and is
//! never rewritten.

use std::ops::Range;

use graphql_parser::Pos;
use graphql_parser::query::{
    Definition, Document, Field, OperationDefinition, Selection, SelectionSet, Value,
    VariableDefinition,
};

use crate::graphql_schema::{GraphQlSchema, TypeKind};

#[cfg(test)]
#[path = "graphql_builder_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_builder_variable_tests.rs"]
mod variable_tests;

#[cfg(test)]
#[path = "graphql_builder_selection_set_tests.rs"]
mod selection_set_tests;

/// The root operation type a path starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RootKind {
    Query,
    Mutation,
    Subscription,
}

impl RootKind {
    fn keyword(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Mutation => "mutation",
            Self::Subscription => "subscription",
        }
    }
}

/// A field (`argument: None`) or one argument of a field, as field names from the root.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SelectionPath {
    pub root: RootKind,
    pub fields: Vec<String>,
    pub argument: Option<String>,
}

impl SelectionPath {
    fn describe(&self) -> String {
        let mut text = format!("{}.{}", self.root.keyword(), self.fields.join("."));
        if let Some(argument) = &self.argument {
            text.push_str(&format!("({argument})"));
        }
        text
    }
}

/// Why the builder left the text alone. Every message says what to do next.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BuilderError {
    #[error("The query has a syntax error ({message}). Fix it to use the builder again.")]
    Unparseable { message: String },
    #[error("The schema has no {path}. Reload the schema if the server changed.")]
    UnknownPath { path: String },
    #[error("The Variables are not a JSON object. Make them one (`{{}}`) to add variables.")]
    VariablesNotObject,
    #[error("The builder could not place its change in this query. Edit the query by hand.")]
    Unlocatable,
}

/// One replacement, against the text as it was after the previous edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub text: String,
}

/// The texts after a toggle, and the edits that produced them (for caret mapping).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuilderEdit {
    pub query: String,
    pub query_edits: Vec<TextEdit>,
    pub variables: String,
    pub variables_edits: Vec<TextEdit>,
}

/// Every path the query's operations select, sorted. Fragments are not followed.
pub fn selected_paths(query: &str) -> Result<Vec<SelectionPath>, BuilderError> {
    let checked = stand_in(query);
    let document = parse(&checked)?;
    let mut paths = Vec::new();
    for definition in &document.definitions {
        if let Definition::Operation(operation) = definition {
            let operation = Operation::of(operation);
            collect(operation.root, &mut Vec::new(), operation.set, &mut paths);
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// The `$variable` the query passes to argument `path` (in the first operation of its
/// root kind), e.g. `c` for `country(code: $c)`; `None` when the argument is absent,
/// given a literal, or the query does not parse.
pub fn argument_variable(query: &str, path: &SelectionPath) -> Option<String> {
    let argument = path.argument.as_deref()?;
    let checked = stand_in(query);
    let document = parse(&checked).ok()?;
    let operation = Operation::find(&document, path.root)?;
    let found = chain(operation.set, &path.fields);
    if found.len() != path.fields.len() {
        return None;
    }
    let (_, _, field) = found.last()?;
    field
        .arguments
        .iter()
        .find_map(|(name, value)| match value {
            Value::Variable(variable) if name == argument => Some(variable.clone()),
            _ => None,
        })
}

/// Tick `path` if the query does not select it, untick it if it does.
///
/// Ticking a field nests the missing selections, and a field returning an object gets
/// a stand-in leaf ([`default_selection`]) so the query stays valid; unticking removes it and every parent
/// left with no selection (the whole operation when it empties). Ticking an argument
/// selects its field, passes `$variable`, declares it in the operation signature and
/// adds it to the Variables JSON as `null`; unticking removes all three once unused.
pub fn toggle(
    schema: &GraphQlSchema,
    query: &str,
    variables: &str,
    path: &SelectionPath,
) -> Result<BuilderEdit, BuilderError> {
    let argument_type = check_path(schema, path)?;
    // A field returning an object needs a selection set to be valid, so ticking one
    // (or one of its arguments) also selects a stand-in leaf inside it.
    let tick_path = match default_selection(schema, path) {
        Some(leaf) => {
            let mut fields = path.fields.clone();
            fields.push(leaf);
            SelectionPath {
                root: path.root,
                fields,
                argument: None,
            }
        }
        None => SelectionPath {
            argument: None,
            ..path.clone()
        },
    };
    let mut builder = Builder {
        query: query.to_string(),
        query_edits: Vec::new(),
        variables: variables.to_string(),
        variables_edits: Vec::new(),
    };
    // Refuse before the first edit, so a broken query is never touched.
    parse(&stand_in(query))?;
    let field_selected = builder.field_selected(path)?;
    match (&path.argument, argument_type) {
        (None, _) if field_selected => builder.untick_field(path)?,
        (None, _) => builder.tick_field(&tick_path)?,
        (Some(argument), Some(ty)) => {
            if !field_selected {
                builder.tick_field(&tick_path)?;
            }
            builder.toggle_argument(path, argument, &ty)?;
        }
        (Some(_), None) => {
            return Err(BuilderError::UnknownPath {
                path: path.describe(),
            });
        }
    }
    Ok(BuilderEdit {
        query: builder.query,
        query_edits: builder.query_edits,
        variables: builder.variables,
        variables_edits: builder.variables_edits,
    })
}

/// The argument's type when the path names one; an error when the schema lacks the path.
fn check_path(
    schema: &GraphQlSchema,
    path: &SelectionPath,
) -> Result<Option<String>, BuilderError> {
    let unknown = || BuilderError::UnknownPath {
        path: path.describe(),
    };
    let root = match path.root {
        RootKind::Query => &schema.query_type,
        RootKind::Mutation => &schema.mutation_type,
        RootKind::Subscription => &schema.subscription_type,
    };
    let mut parent = root.as_deref().ok_or_else(unknown)?;
    let mut last = None;
    for name in &path.fields {
        let field = schema
            .type_named(parent)
            .and_then(|ty| ty.fields.iter().find(|field| &field.name == name))
            .ok_or_else(unknown)?;
        parent = field.ty.named_type().unwrap_or("");
        last = Some(field);
    }
    let last = last.ok_or_else(unknown)?;
    match &path.argument {
        None => Ok(None),
        Some(argument) => last
            .args
            .iter()
            .find(|candidate| &candidate.name == argument)
            .map(|argument| Some(argument.ty.to_string()))
            .ok_or_else(unknown),
    }
}

/// The leaf to select inside the field `path` ends at when that field returns a type
/// with fields: its `id`, else its first leaf field without required arguments, else
/// `__typename` (valid on every object, interface and union). `None` for a leaf field.
fn default_selection(schema: &GraphQlSchema, path: &SelectionPath) -> Option<String> {
    let root = match path.root {
        RootKind::Query => schema.query_type.as_deref(),
        RootKind::Mutation => schema.mutation_type.as_deref(),
        RootKind::Subscription => schema.subscription_type.as_deref(),
    };
    let mut ty = schema.type_named(root?)?;
    for name in &path.fields {
        let field = ty.fields.iter().find(|field| &field.name == name)?;
        ty = schema.type_named(field.ty.named_type()?)?;
    }
    if !matches!(
        ty.kind,
        TypeKind::Object | TypeKind::Interface | TypeKind::Union
    ) {
        return None;
    }
    let leaves = ty.fields.iter().filter(|field| {
        let is_leaf = field
            .ty
            .named_type()
            .and_then(|name| schema.type_named(name))
            .is_none_or(|ty| matches!(ty.kind, TypeKind::Scalar | TypeKind::Enum));
        let needs_argument = field.args.iter().any(|argument| {
            argument.ty.kind == TypeKind::NonNull && argument.default_value.is_none()
        });
        is_leaf && !needs_argument
    });
    let leaves: Vec<_> = leaves.collect();
    let leaf = leaves
        .iter()
        .find(|field| field.name == "id")
        .or_else(|| leaves.first())
        .map_or("__typename", |field| field.name.as_str());
    Some(leaf.to_string())
}

/// `text` with each `{{variable}}` replaced by a same-length `$___…` variable reference.
///
/// `Decision:` mirrors `request_editor::graphql_diagnostics::diagnose` (not reachable from
/// here: `request_editor` depends on this crate). Same length keeps every byte offset
/// the parser reports valid in the original text.
fn stand_in(text: &str) -> String {
    let mut checked = String::with_capacity(text.len());
    let mut cursor = 0;
    for span in variables::spans(text, &variables::ScopeStack::new()) {
        checked.push_str(text.get(cursor..span.range.start).unwrap_or(""));
        let length = span.range.end.saturating_sub(span.range.start);
        checked.push('$');
        checked.extend(std::iter::repeat_n('_', length.saturating_sub(1)));
        cursor = span.range.end;
    }
    checked.push_str(text.get(cursor..).unwrap_or(""));
    checked
}

/// A blank query is an empty document, so the builder can start one.
fn parse(checked: &str) -> Result<Document<'_, String>, BuilderError> {
    if checked.trim().is_empty() {
        return Ok(Document {
            definitions: Vec::new(),
        });
    }
    graphql_parser::parse_query(checked).map_err(|error| BuilderError::Unparseable {
        message: error.to_string(),
    })
}

/// The parts of an operation definition the builder edits.
struct Operation<'d, 'a> {
    root: RootKind,
    shorthand: bool,
    position: Pos,
    variables: &'d [VariableDefinition<'a, String>],
    set: &'d SelectionSet<'a, String>,
}

impl<'d, 'a> Operation<'d, 'a> {
    fn of(operation: &'d OperationDefinition<'a, String>) -> Self {
        match operation {
            OperationDefinition::SelectionSet(set) => Self {
                root: RootKind::Query,
                shorthand: true,
                position: set.span.0,
                variables: &[],
                set,
            },
            OperationDefinition::Query(query) => Self {
                root: RootKind::Query,
                shorthand: false,
                position: query.position,
                variables: &query.variable_definitions,
                set: &query.selection_set,
            },
            OperationDefinition::Mutation(mutation) => Self {
                root: RootKind::Mutation,
                shorthand: false,
                position: mutation.position,
                variables: &mutation.variable_definitions,
                set: &mutation.selection_set,
            },
            OperationDefinition::Subscription(subscription) => Self {
                root: RootKind::Subscription,
                shorthand: false,
                position: subscription.position,
                variables: &subscription.variable_definitions,
                set: &subscription.selection_set,
            },
        }
    }

    /// The first operation of `root`'s kind: the one the builder edits.
    fn find(document: &'d Document<'a, String>, root: RootKind) -> Option<Self> {
        document
            .definitions
            .iter()
            .find_map(|definition| match definition {
                Definition::Operation(operation) => {
                    Some(Self::of(operation)).filter(|operation| operation.root == root)
                }
                Definition::Fragment(_) => None,
            })
    }
}

fn collect(
    root: RootKind,
    prefix: &mut Vec<String>,
    set: &SelectionSet<'_, String>,
    paths: &mut Vec<SelectionPath>,
) {
    for selection in &set.items {
        let Selection::Field(field) = selection else {
            continue;
        };
        prefix.push(field.name.clone());
        paths.push(SelectionPath {
            root,
            fields: prefix.clone(),
            argument: None,
        });
        for (argument, _) in &field.arguments {
            paths.push(SelectionPath {
                root,
                fields: prefix.clone(),
                argument: Some(argument.clone()),
            });
        }
        collect(root, prefix, &field.selection_set, paths);
        prefix.pop();
    }
}

/// The fields matching `names` from `set` down, as far as the query selects them.
fn chain<'d, 'a>(
    set: &'d SelectionSet<'a, String>,
    names: &[String],
) -> Vec<(&'d SelectionSet<'a, String>, usize, &'d Field<'a, String>)> {
    let mut found = Vec::new();
    let mut set = set;
    for name in names {
        let Some((index, field)) =
            set.items
                .iter()
                .enumerate()
                .find_map(|(index, selection)| match selection {
                    Selection::Field(field) if &field.name == name => Some((index, field)),
                    _ => None,
                })
        else {
            break;
        };
        found.push((set, index, field));
        set = &field.selection_set;
    }
    found
}

struct Builder {
    query: String,
    query_edits: Vec<TextEdit>,
    variables: String,
    variables_edits: Vec<TextEdit>,
}

impl Builder {
    fn edit_query(&mut self, range: Range<usize>, text: String) {
        self.query.replace_range(range.clone(), &text);
        self.query_edits.push(TextEdit { range, text });
    }

    fn edit_variables(&mut self, range: Range<usize>, text: String) {
        self.variables.replace_range(range.clone(), &text);
        self.variables_edits.push(TextEdit { range, text });
    }

    fn field_selected(&self, path: &SelectionPath) -> Result<bool, BuilderError> {
        let checked = stand_in(&self.query);
        let document = parse(&checked)?;
        Ok(Operation::find(&document, path.root)
            .is_some_and(|operation| chain(operation.set, &path.fields).len() == path.fields.len()))
    }

    fn tick_field(&mut self, path: &SelectionPath) -> Result<(), BuilderError> {
        let checked = stand_in(&self.query);
        let document = parse(&checked)?;
        let Some(operation) = Operation::find(&document, path.root) else {
            let body = nested(&path.fields, "  ");
            let operation = format!("{} {{\n  {body}\n}}", path.root.keyword());
            let end = self.query.len();
            let trimmed = self.query.trim_end().len();
            let text = if trimmed == 0 {
                operation
            } else {
                format!("\n\n{operation}")
            };
            let start = if trimmed == 0 { 0 } else { trimmed };
            self.edit_query(start..end, text);
            return Ok(());
        };
        let found = chain(operation.set, &path.fields);
        let remaining = path.fields.get(found.len()..).unwrap_or(&[]);
        let (range, text) = match found.last() {
            Some((parent, index, field)) if field.selection_set.items.is_empty() => {
                let start = offset(&checked, field.position).ok_or(BuilderError::Unlocatable)?;
                let end = selection_end(&checked, parent, *index)?;
                let indent = indent_at(&checked, start);
                let inner = format!("{indent}  ");
                (
                    end..end,
                    format!(" {{\n{inner}{}\n{indent}}}", nested(remaining, &inner)),
                )
            }
            Some((_, _, field)) => insert_into(&checked, &field.selection_set, remaining)?,
            None => insert_into(&checked, operation.set, remaining)?,
        };
        self.edit_query(range, text);
        Ok(())
    }

    fn untick_field(&mut self, path: &SelectionPath) -> Result<(), BuilderError> {
        let checked = stand_in(&self.query);
        let document = parse(&checked)?;
        let operation = Operation::find(&document, path.root).ok_or(BuilderError::Unlocatable)?;
        let found = chain(operation.set, &path.fields);
        // The outermost field the removal empties: a parent left with no selection goes.
        let mut target = found.len().saturating_sub(1);
        while target > 0
            && found
                .get(target)
                .is_some_and(|(set, _, _)| set.items.len() == 1)
        {
            target -= 1;
        }
        let (set, index, _) = found.get(target).ok_or(BuilderError::Unlocatable)?;
        let (range, names) = if target == 0 && set.items.len() == 1 {
            let start = offset(&checked, operation.position).ok_or(BuilderError::Unlocatable)?;
            let end = close_of(&checked, operation.set)? + 1;
            let start = if checked
                .get(..start)
                .is_some_and(|head| head.trim().is_empty())
            {
                0
            } else {
                trim_back(&checked, start)
            };
            let names = operation
                .variables
                .iter()
                .map(|definition| definition.name.clone())
                .collect::<Vec<_>>();
            (start..end, names)
        } else {
            let start = selection_start(&checked, set, *index)?;
            let end = selection_end(&checked, set, *index)?;
            let range = trim_back(&checked, start)..end;
            let names = referenced(checked.get(range.clone()).unwrap_or(""));
            (range, names)
        };
        let whole_operation = target == 0 && set.items.len() == 1;
        self.edit_query(range, String::new());
        if whole_operation {
            if self.query.trim().is_empty() && !self.query.is_empty() {
                let len = self.query.len();
                self.edit_query(0..len, String::new());
            }
            for name in names {
                self.remove_json_key(&name)?;
            }
            Ok(())
        } else {
            self.drop_unused(path.root, &names)
        }
    }

    fn toggle_argument(
        &mut self,
        path: &SelectionPath,
        argument: &str,
        ty: &str,
    ) -> Result<(), BuilderError> {
        let checked = stand_in(&self.query);
        let document = parse(&checked)?;
        let operation = Operation::find(&document, path.root).ok_or(BuilderError::Unlocatable)?;
        let (_, _, field) = chain(operation.set, &path.fields)
            .pop()
            .ok_or(BuilderError::Unlocatable)?;
        let start = offset(&checked, field.position).ok_or(BuilderError::Unlocatable)?;
        let name_end = field_name_end(&checked, start);
        let open = skip_space(&checked, name_end);
        let has_parens = checked
            .get(open..)
            .is_some_and(|rest| rest.starts_with('('));
        if let Some((_, value)) = field.arguments.iter().find(|(name, _)| name == argument) {
            let names = match value {
                Value::Variable(name) => vec![name.clone()],
                _ => Vec::new(),
            };
            let (close, items) = bracket_items(&checked, open).ok_or(BuilderError::Unlocatable)?;
            let index = items
                .iter()
                .position(|item| item.key == argument)
                .ok_or(BuilderError::Unlocatable)?;
            let range = match remove_item(&items, index) {
                Some(range) => range,
                None => name_end..close + 1,
            };
            self.edit_query(range, String::new());
            return self.drop_unused(path.root, &names);
        }

        let taken: Vec<&str> = operation
            .variables
            .iter()
            .map(|definition| definition.name.as_str())
            .collect();
        let variable = std::iter::once(argument.to_string())
            .chain((2..).map(|number| format!("{argument}{number}")))
            .find(|candidate| !taken.contains(&candidate.as_str()))
            .unwrap_or_else(|| argument.to_string());
        let (range, text) = if has_parens {
            let (close, items) = bracket_items(&checked, open).ok_or(BuilderError::Unlocatable)?;
            match items.last() {
                Some(last) => (last.end..last.end, format!(", {argument}: ${variable}")),
                None => (open + 1..close, format!("{argument}: ${variable}")),
            }
        } else {
            (name_end..name_end, format!("({argument}: ${variable})"))
        };
        let definitions_open = self.definitions_open(&checked, &operation)?;
        let set_open = offset(&checked, operation.set.span.0).ok_or(BuilderError::Unlocatable)?;
        let definition = format!("${variable}: {ty}");
        let (definition_range, definition_text) = match definitions_open {
            Some(open) => {
                let (close, items) =
                    bracket_items(&checked, open).ok_or(BuilderError::Unlocatable)?;
                match items.last() {
                    Some(last) => (last.end..last.end, format!(", {definition}")),
                    None => (open + 1..close, definition),
                }
            }
            None if operation.shorthand => (set_open..set_open, format!("query ({definition}) ")),
            None => {
                let at = trim_back(&checked, set_open);
                (at..at, format!("({definition})"))
            }
        };
        // The signature precedes the field, so edit the field first to keep offsets valid.
        self.edit_query(range, text);
        self.edit_query(definition_range, definition_text);
        self.add_json_key(&variable)
    }

    /// The `(` of the operation's variable definitions, when it has any.
    fn definitions_open(
        &self,
        checked: &str,
        operation: &Operation<'_, '_>,
    ) -> Result<Option<usize>, BuilderError> {
        if operation.variables.is_empty() {
            return Ok(None);
        }
        let start = offset(checked, operation.position).ok_or(BuilderError::Unlocatable)?;
        checked
            .get(start..)
            .and_then(|rest| rest.find('('))
            .map(|index| Some(start + index))
            .ok_or(BuilderError::Unlocatable)
    }

    /// Remove each of `names`' definition and JSON key once nothing references it.
    fn drop_unused(&mut self, root: RootKind, names: &[String]) -> Result<(), BuilderError> {
        for name in names {
            let checked = stand_in(&self.query);
            let document = parse(&checked)?;
            let Some(operation) = Operation::find(&document, root) else {
                continue;
            };
            if referenced(&checked)
                .iter()
                .filter(|used| *used == name)
                .count()
                > 1
            {
                continue;
            }
            let Some(open) = self.definitions_open(&checked, &operation)? else {
                continue;
            };
            let (close, items) = bracket_items(&checked, open).ok_or(BuilderError::Unlocatable)?;
            let key = format!("${name}");
            let Some(index) = items.iter().position(|item| item.key == key) else {
                continue;
            };
            let range = match remove_item(&items, index) {
                Some(range) => range,
                None => trim_back(&checked, open)..close + 1,
            };
            self.edit_query(range, String::new());
            self.remove_json_key(name)?;
        }
        Ok(())
    }

    fn json_object(&self) -> Result<Option<(usize, usize, Vec<Item>)>, BuilderError> {
        let open = self.variables.len() - self.variables.trim_start().len();
        if self.variables.trim().is_empty() {
            return Ok(None);
        }
        if !self
            .variables
            .get(open..)
            .is_some_and(|rest| rest.starts_with('{'))
        {
            return Err(BuilderError::VariablesNotObject);
        }
        let (close, items) =
            bracket_items(&self.variables, open).ok_or(BuilderError::VariablesNotObject)?;
        Ok(Some((open, close, items)))
    }

    fn add_json_key(&mut self, name: &str) -> Result<(), BuilderError> {
        let key = json_key(name);
        let entry = format!("{key}: null");
        let (range, text) = match self.json_object()? {
            None => (0..self.variables.len(), format!("{{\n  {entry}\n}}")),
            Some((_, _, items)) if items.iter().any(|item| item.key == key) => return Ok(()),
            Some((open, close, items)) => match items.last() {
                Some(last) => {
                    let indent = indent_at(&self.variables, last.start);
                    (last.end..last.end, format!(",\n{indent}{entry}"))
                }
                None => (open + 1..close, format!("\n  {entry}\n")),
            },
        };
        self.edit_variables(range, text);
        Ok(())
    }

    fn remove_json_key(&mut self, name: &str) -> Result<(), BuilderError> {
        let key = json_key(name);
        let Some((open, close, items)) = self.json_object()? else {
            return Ok(());
        };
        let Some(index) = items.iter().position(|item| item.key == key) else {
            return Ok(());
        };
        let range = remove_item(&items, index).unwrap_or(open + 1..close);
        self.edit_variables(range, String::new());
        Ok(())
    }
}

fn json_key(name: &str) -> String {
    serde_json::Value::String(name.to_string()).to_string()
}

/// `a { b { c } }` as text at `indent`, one selection per line.
fn nested(fields: &[String], indent: &str) -> String {
    match fields.split_first() {
        None => String::new(),
        Some((name, [])) => name.clone(),
        Some((name, rest)) => {
            let inner = format!("{indent}  ");
            format!("{name} {{\n{inner}{}\n{indent}}}", nested(rest, &inner))
        }
    }
}

/// The edit appending `fields` to a non-empty selection set, matching its layout.
fn insert_into(
    checked: &str,
    set: &SelectionSet<'_, String>,
    fields: &[String],
) -> Result<(Range<usize>, String), BuilderError> {
    let last = set
        .items
        .len()
        .checked_sub(1)
        .ok_or(BuilderError::Unlocatable)?;
    let end = selection_end(checked, set, last)?;
    let close = close_of(checked, set)?;
    let multiline = checked
        .get(end..close)
        .is_some_and(|gap| gap.contains('\n'));
    let text = if multiline {
        let indent = indent_at(checked, selection_start(checked, set, last)?);
        format!("\n{indent}{}", nested(fields, indent))
    } else {
        format!(" {}", inline(fields))
    };
    Ok((end..end, text))
}

fn inline(fields: &[String]) -> String {
    match fields.split_first() {
        None => String::new(),
        Some((name, [])) => name.clone(),
        Some((name, rest)) => format!("{name} {{ {} }}", inline(rest)),
    }
}

fn selection_position(selection: &Selection<'_, String>) -> Pos {
    match selection {
        Selection::Field(field) => field.position,
        Selection::FragmentSpread(spread) => spread.position,
        Selection::InlineFragment(fragment) => fragment.position,
    }
}

fn selection_start(
    checked: &str,
    set: &SelectionSet<'_, String>,
    index: usize,
) -> Result<usize, BuilderError> {
    set.items
        .get(index)
        .and_then(|selection| offset(checked, selection_position(selection)))
        .ok_or(BuilderError::Unlocatable)
}

/// The end of a selection: the next selection's start (or the set's `}`), less the
/// whitespace and commas before it.
fn selection_end(
    checked: &str,
    set: &SelectionSet<'_, String>,
    index: usize,
) -> Result<usize, BuilderError> {
    let bound = if index + 1 < set.items.len() {
        selection_start(checked, set, index + 1)?
    } else {
        close_of(checked, set)?
    };
    Ok(trim_back(checked, bound))
}

fn close_of(checked: &str, set: &SelectionSet<'_, String>) -> Result<usize, BuilderError> {
    offset(checked, set.span.1)
        .filter(|&close| {
            checked
                .get(close..)
                .is_some_and(|rest| rest.starts_with('}'))
        })
        .ok_or(BuilderError::Unlocatable)
}

/// Back from `index` over whitespace and commas.
fn trim_back(text: &str, index: usize) -> usize {
    text.get(..index).map_or(index, |head| {
        head.trim_end_matches(|character: char| character.is_whitespace() || character == ',')
            .len()
    })
}

fn skip_space(text: &str, index: usize) -> usize {
    text.get(index..)
        .map_or(index, |rest| index + rest.len() - rest.trim_start().len())
}

/// The leading whitespace of the line holding `index`.
fn indent_at(text: &str, index: usize) -> &str {
    let head = text.get(..index).unwrap_or("");
    let line_start = head.rfind('\n').map_or(0, |newline| newline + 1);
    let line = text.get(line_start..).unwrap_or("");
    let width = line.len() - line.trim_start_matches([' ', '\t']).len();
    line.get(..width).unwrap_or("")
}

fn is_name_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

fn name_end(text: &str, start: usize) -> usize {
    text.get(start..).map_or(start, |rest| {
        start
            + rest
                .find(|character| !is_name_char(character))
                .unwrap_or(rest.len())
    })
}

/// After `alias: name` (or `name`) of a field starting at `start`.
fn field_name_end(text: &str, start: usize) -> usize {
    let first = name_end(text, start);
    let colon = skip_space(text, first);
    if text.get(colon..).is_some_and(|rest| rest.starts_with(':')) {
        name_end(text, skip_space(text, colon + 1))
    } else {
        first
    }
}

/// The `$name`s referenced in `text`, in order, repeats included.
fn referenced(text: &str) -> Vec<String> {
    text.match_indices('$')
        .map(|(index, _)| {
            let end = name_end(text, index + 1);
            text.get(index + 1..end).unwrap_or("").to_string()
        })
        .filter(|name| !name.is_empty())
        .collect()
}

/// A parser position as a byte offset, following `graphql-parser`'s column rules (a tab
/// is 8 columns; `\r` and a BOM are none; every other character is one).
fn offset(text: &str, position: Pos) -> Option<usize> {
    let mut line_start = 0;
    for _ in 1..position.line {
        line_start += text.get(line_start..)?.find('\n')? + 1;
    }
    let line = text.get(line_start..)?;
    let mut column = 1;
    for (index, character) in line.char_indices() {
        if column == position.column {
            return Some(line_start + index);
        }
        if column > position.column || character == '\n' {
            return None;
        }
        match character {
            '\t' => column += 8,
            '\r' | '\u{feff}' => {}
            _ => column += 1,
        }
    }
    (column == position.column).then_some(line_start + line.len())
}

/// One `key: value` entry of an argument list, a variable signature or a JSON object.
struct Item {
    /// The key as written: `code`, `$code` or `"code"`.
    key: String,
    start: usize,
    end: usize,
}

/// The entries directly inside the bracket at `open`, and its matching close. Strings,
/// `#` comments and nested brackets (placeholders' `{{ }}` included) are skipped.
fn bracket_items(text: &str, open: usize) -> Option<(usize, Vec<Item>)> {
    let bytes = text.as_bytes();
    let mut items: Vec<Item> = Vec::new();
    let mut depth = 0usize;
    let mut index = open + 1;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    if let Some(last) = items.last_mut() {
                        last.end = trim_back(text, index).max(last.start);
                    }
                    return Some((index, items));
                }
                depth -= 1;
            }
            b'#' => {
                index = text
                    .get(index..)?
                    .find('\n')
                    .map_or(text.len(), |at| index + at);
                continue;
            }
            b'"' | b'$' | b'_' | b'a'..=b'z' | b'A'..=b'Z' => {
                let token_end = if byte == b'"' {
                    string_end(bytes, index)?
                } else {
                    name_end(text, index + 1)
                };
                let after = skip_space(text, token_end);
                if depth == 0 && bytes.get(after) == Some(&b':') {
                    if let Some(last) = items.last_mut() {
                        last.end = trim_back(text, index).max(last.start);
                    }
                    items.push(Item {
                        key: text.get(index..token_end)?.to_string(),
                        start: index,
                        end: token_end,
                    });
                }
                index = token_end;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// The byte after the string starting at `start` (a `"`).
fn string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    let mut escaped = false;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'"' if !escaped => return Some(index + 1),
            b'\\' => escaped = !escaped,
            _ => escaped = false,
        }
        index += 1;
    }
    None
}

/// The range removing entry `index` with one separator; `None` when it is the only one.
fn remove_item(items: &[Item], index: usize) -> Option<Range<usize>> {
    let item = items.get(index)?;
    if index == 0 {
        items.get(1).map(|next| item.start..next.start)
    } else {
        items.get(index - 1).map(|previous| previous.end..item.end)
    }
}
