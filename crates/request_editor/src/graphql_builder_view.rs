//! The Explorer's checkbox query builder (PRD REQ-GQL-03, board 103:1528): each field
//! and argument row of the schema tree carries a checkbox bound two-way to the query
//! through `http_engine::graphql_builder`. Ticking writes the query (and, for an
//! argument, the `$variable`, its declaration and its Variables JSON key); editing the
//! query re-ticks the tree after a short debounce. A query the parser cannot read
//! disables the checkboxes under a banner instead of being rewritten.
//!
//! `Decision:` each toggle lands as ONE undoable edit per editor — the span covering
//! all of the builder's byte-range edits — so one undo reverts one tick; the caret is
//! mapped through the builder's `query_edits` so it stays on the text it was on.
//!
//! `Decision:` an argument's inline value commits on Enter, blur or leaving the row,
//! and is coerced by the argument's schema type: String, ID, enums and custom scalars
//! become a JSON string (`12` -> `"12"`, `{{token}}` -> `"{{token}}"`); Int, Float,
//! Boolean, lists and input objects take the JSON literal, and a bare `{{limit}}`
//! passes through unquoted. Empty is `null`. The value goes to the `$variable` the
//! query passes the argument, whoever wrote it. The box is write-only: it shows what
//! was typed in it, not later hand edits of the Variables JSON.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Context, SharedString, Task, Window};
use http_engine::graphql_builder::{self, BuilderEdit, RootKind, SelectionPath, TextEdit};
use http_engine::graphql_schema::{GraphQlSchema, TypeKind};
use ui::ToggleState;

use crate::graphql_editor::GraphQlEditor;

#[cfg(test)]
#[path = "graphql_builder_view_tests.rs"]
pub(crate) mod tests;

/// The banner over a disabled tree (board text).
pub const PARSE_ERROR_BANNER: &str = "Fix the query's syntax to edit it from the Explorer.";
/// Test hook: the banner.
pub const BUILDER_BANNER_SELECTOR: &str = "graphql-builder-banner";
/// Test hook prefix: a row's checkbox is `graphql-builder-check-<row key>`.
pub const BUILDER_CHECK_PREFIX: &str = "graphql-builder-check-";

/// How long the query must rest before the tree re-ticks.
const REPARSE_DEBOUNCE: Duration = Duration::from_millis(150);
/// Past this many bytes the re-parse runs off the foreground thread.
const BACKGROUND_PARSE_BYTES: usize = 16 * 1024;

/// What the query selects, as the tree shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum BuilderSelection {
    /// Not parsed yet: every checkbox is off but usable.
    #[default]
    Unknown,
    Parsed(Arc<BTreeSet<SelectionPath>>),
    /// The query does not parse: checkboxes are disabled under the banner, still
    /// showing the last selection that parsed (so a typo does not blank the tree).
    Unparseable(Arc<BTreeSet<SelectionPath>>),
}

impl BuilderSelection {
    fn of(query: &str) -> Self {
        match graphql_builder::selected_paths(query) {
            Ok(paths) => Self::Parsed(Arc::new(paths.into_iter().collect())),
            Err(_) => Self::Unparseable(Arc::default()),
        }
    }

    /// `next`, keeping this selection's ticks when `next` is unparseable.
    pub fn followed_by(&self, next: Self) -> Self {
        match (self, next) {
            (Self::Parsed(last) | Self::Unparseable(last), Self::Unparseable(_)) => {
                Self::Unparseable(last.clone())
            }
            (_, next) => next,
        }
    }

    pub fn is_unparseable(&self) -> bool {
        matches!(self, Self::Unparseable(_))
    }

    fn contains(&self, path: &SelectionPath) -> bool {
        match self {
            Self::Parsed(paths) | Self::Unparseable(paths) => paths.contains(path),
            Self::Unknown => false,
        }
    }

    /// A row's checkbox: an argument or leaf is ticked or off; a field whose type has
    /// fields is partial while some of them are unselected.
    pub fn check_state(&self, schema: Option<&GraphQlSchema>, path: &SelectionPath) -> ToggleState {
        if !self.contains(path) {
            return ToggleState::Unselected;
        }
        if path.argument.is_some() {
            return ToggleState::Selected;
        }
        let children = schema
            .map(|schema| child_field_names(schema, path))
            .unwrap_or_default();
        let all = children.iter().all(|name| {
            let mut fields = path.fields.clone();
            fields.push(name.clone());
            self.contains(&SelectionPath {
                root: path.root,
                fields,
                argument: None,
            })
        });
        if all {
            ToggleState::Selected
        } else {
            ToggleState::Indeterminate
        }
    }
}

/// The selection path an Explorer row key names: `Query/country/name` is a field,
/// `Query/country(code)` an argument of `country`.
pub fn path_of_key(key: &str) -> Option<SelectionPath> {
    let (field_key, argument) = match key.strip_suffix(')') {
        Some(rest) => {
            let open = rest.rfind('(')?;
            (rest.get(..open)?, Some(rest.get(open + 1..)?.to_string()))
        }
        None => (key, None),
    };
    let mut parts = field_key.split('/');
    let root = match parts.next()? {
        "Query" => RootKind::Query,
        "Mutation" => RootKind::Mutation,
        "Subscription" => RootKind::Subscription,
        _ => return None,
    };
    let fields: Vec<String> = parts.map(str::to_string).collect();
    if fields.is_empty() {
        return None;
    }
    Some(SelectionPath {
        root,
        fields,
        argument,
    })
}

/// The field names of the type `path` (a field) returns.
fn child_field_names(schema: &GraphQlSchema, path: &SelectionPath) -> Vec<String> {
    let root = match path.root {
        RootKind::Query => schema.query_type.as_deref(),
        RootKind::Mutation => schema.mutation_type.as_deref(),
        RootKind::Subscription => schema.subscription_type.as_deref(),
    };
    let mut ty = root.and_then(|name| schema.type_named(name));
    for name in &path.fields {
        ty = ty
            .and_then(|ty| ty.fields.iter().find(|field| &field.name == name))
            .and_then(|field| field.ty.named_type())
            .and_then(|name| schema.type_named(name));
    }
    ty.map(|ty| ty.fields.iter().map(|field| field.name.clone()).collect())
        .unwrap_or_default()
}

/// The one replacement turning `old` into `new`: their differing middle.
fn covering_edit(old: &str, new: &str) -> (Range<usize>, String) {
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let limit = old.len().min(new.len()) - prefix;
    let mut suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(limit)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    let text = new.get(prefix..new.len() - suffix).unwrap_or_default();
    (prefix..old.len() - suffix, text.to_string())
}

/// Where `offset` lands after `edits` (each against the text the previous one left).
/// An offset inside a replaced span moves to its start.
pub fn map_offset(mut offset: usize, edits: &[TextEdit]) -> usize {
    for edit in edits {
        if offset >= edit.range.end && offset > edit.range.start {
            offset = offset - edit.range.len() + edit.text.len();
        } else if offset > edit.range.start {
            offset = edit.range.start;
        }
    }
    offset
}

/// Whether argument `path` takes a string on the wire (String, ID, enums, custom
/// scalars) rather than a JSON literal (Int, Float, Boolean, input objects, lists).
fn argument_takes_string(schema: &GraphQlSchema, path: &SelectionPath) -> bool {
    let Some(argument) = path.argument.as_deref() else {
        return true;
    };
    let mut parent = SelectionPath {
        root: path.root,
        fields: path.fields.clone(),
        argument: None,
    };
    let Some(field_name) = parent.fields.pop() else {
        return true;
    };
    let root = match path.root {
        RootKind::Query => schema.query_type.as_deref(),
        RootKind::Mutation => schema.mutation_type.as_deref(),
        RootKind::Subscription => schema.subscription_type.as_deref(),
    };
    let mut ty = root.and_then(|name| schema.type_named(name));
    for name in &parent.fields {
        ty = ty
            .and_then(|ty| ty.fields.iter().find(|field| &field.name == name))
            .and_then(|field| field.ty.named_type())
            .and_then(|name| schema.type_named(name));
    }
    let Some(input) = ty
        .and_then(|ty| ty.fields.iter().find(|field| field.name == field_name))
        .and_then(|field| field.args.iter().find(|input| input.name == argument))
    else {
        return true;
    };
    let mut reference = &input.ty;
    loop {
        if reference.kind == TypeKind::List {
            return false;
        }
        match &reference.of_type {
            Some(inner) => reference = inner,
            None => break,
        }
    }
    match reference.name.as_deref() {
        Some("Int" | "Float" | "Boolean") => false,
        Some(name) => schema
            .type_named(name)
            .is_none_or(|ty| ty.kind != TypeKind::InputObject),
        None => true,
    }
}

/// The JSON text a typed argument value stands for (module docs). A bare `{{var}}`
/// for a literal-typed argument passes through unquoted so it substitutes as a number
/// or boolean; for a string-typed one it is quoted like any other text.
pub(crate) fn argument_json(value: &str, takes_string: bool) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::from("null");
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value).ok();
    if takes_string {
        return match parsed {
            Some(serde_json::Value::String(_)) => value.to_string(),
            _ => serde_json::Value::String(value.to_string()).to_string(),
        };
    }
    if parsed.is_some() || is_placeholder(value) {
        return value.to_string();
    }
    serde_json::Value::String(value.to_string()).to_string()
}

/// Whether `value` is exactly one `{{variable}}` placeholder.
fn is_placeholder(value: &str) -> bool {
    variables::spans(value, &variables::ScopeStack::new())
        .first()
        .is_some_and(|span| span.range == (0..value.len()))
}

/// `variables` with the top-level key `name` set to the JSON text `value`, as a
/// byte-range edit of the value only; `None` when the text has no such key.
fn set_json_value(variables: &str, name: &str, value: &str) -> Option<String> {
    let start = top_level_value_start(variables, name)?;
    let end = start + json_value_len(variables.get(start..)?)?;
    let mut text = variables.to_string();
    text.replace_range(start..end, value);
    Some(text)
}

/// The byte length of the value `rest` starts with: one JSON value, or a bare
/// `{{placeholder}}` an earlier commit wrote.
fn json_value_len(rest: &str) -> Option<usize> {
    if rest.starts_with("{{") {
        return rest.find("}}").map(|end| end + 2);
    }
    let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<serde_json::Value>();
    stream.next()?.ok()?;
    Some(stream.byte_offset())
}

/// The offset of the value of top-level key `name` in a JSON object text.
fn top_level_value_start(text: &str, name: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b'"' => {
                let start = index;
                index += 1;
                while let Some(&byte) = bytes.get(index) {
                    match byte {
                        b'\\' => index += 1,
                        b'"' => break,
                        _ => {}
                    }
                    index += 1;
                }
                let key_end = index + 1;
                let after =
                    key_end + text.get(key_end..)?.len() - text.get(key_end..)?.trim_start().len();
                if depth == 1
                    && bytes.get(after) == Some(&b':')
                    && serde_json::from_str::<String>(text.get(start..key_end)?).ok()? == name
                {
                    let value = after + 1;
                    let rest = text.get(value..)?;
                    return Some(value + rest.len() - rest.trim_start().len());
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// The editor-side state of the builder.
#[derive(Default)]
pub(crate) struct BuilderSync {
    /// The debounced re-parse; replacing it cancels the older one.
    pending_parse: Option<Task<()>>,
    /// The query text the tree was last ticked from, so the edit event a builder
    /// change raises does not parse the same text a second time.
    parsed_query: Option<String>,
}

impl GraphQlEditor {
    /// Re-tick the tree from the query now.
    pub(crate) fn refresh_builder_now(&mut self, cx: &mut Context<Self>) {
        self.builder.pending_parse = None;
        let query = self.query_input.read(cx).text();
        let selection = BuilderSelection::of(&query);
        self.builder.parsed_query = Some(query);
        self.explorer.update(cx, |explorer, cx| {
            explorer.set_builder_selection(selection, cx)
        });
    }

    /// Re-tick the tree once the query rests; a large query parses in the background.
    pub(crate) fn schedule_builder_parse(&mut self, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).text();
        if self.builder.parsed_query.as_ref() == Some(&query) {
            self.builder.pending_parse = None;
            return;
        }
        self.builder.parsed_query = Some(query.clone());
        self.builder.pending_parse = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REPARSE_DEBOUNCE).await;
            let selection = if query.len() > BACKGROUND_PARSE_BYTES {
                cx.background_spawn(async move { BuilderSelection::of(&query) })
                    .await
            } else {
                BuilderSelection::of(&query)
            };
            this.update(cx, |editor, cx| {
                editor.explorer.update(cx, |explorer, cx| {
                    explorer.set_builder_selection(selection, cx)
                });
            })
            .ok();
        }));
    }

    /// Tick or untick `path` from its checkbox (or Space).
    pub(crate) fn toggle_builder_path(
        &mut self,
        path: &SelectionPath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(schema) = self.schema() else {
            return;
        };
        let query = self.query_input.read(cx).text();
        let variables = self.variables_input.read(cx).text();
        match graphql_builder::toggle(&schema, &query, &variables, path) {
            Ok(edit) => self.apply_builder_edit(&edit, &edit.variables, window, cx),
            Err(error) => self.show_builder_error(error.to_string(), cx),
        }
    }

    /// Give `path` (an argument) the typed `value`: tick it if it is not, then write
    /// the value into its Variables JSON key.
    pub(crate) fn set_builder_argument_value(
        &mut self,
        path: &SelectionPath,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(schema) = self.schema() else {
            return;
        };
        if path.argument.is_none() {
            return;
        }
        let query = self.query_input.read(cx).text();
        let variables = self.variables_input.read(cx).text();
        let selected = match graphql_builder::selected_paths(&query) {
            Ok(paths) => paths.contains(path),
            Err(error) => return self.show_builder_error(error.to_string(), cx),
        };
        let edit = if selected {
            BuilderEdit {
                query: query.clone(),
                query_edits: Vec::new(),
                variables: variables.clone(),
                variables_edits: Vec::new(),
            }
        } else {
            match graphql_builder::toggle(&schema, &query, &variables, path) {
                Ok(edit) => edit,
                Err(error) => return self.show_builder_error(error.to_string(), cx),
            }
        };
        // The query names the variable, whoever wrote it (`country(code: $c)` -> `c`).
        let Some(variable) = graphql_builder::argument_variable(&edit.query, path) else {
            return self.show_builder_error(
                String::from(
                    "This argument has a literal value in the query. Pass it a $variable to set it here.",
                ),
                cx,
            );
        };
        let json = argument_json(value, argument_takes_string(&schema, path));
        let Some(new_variables) = set_json_value(&edit.variables, &variable, &json) else {
            return self.show_builder_error(
                format!("The Variables have no \"{variable}\" key. Add it to set its value."),
                cx,
            );
        };
        self.apply_builder_edit(&edit, &new_variables, window, cx);
    }

    /// Write the builder's texts as one undoable edit per editor, carets mapped.
    fn apply_builder_edit(
        &mut self,
        edit: &BuilderEdit,
        variables: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query_edits = edit.query_edits.clone();
        let new_query = edit.query.clone();
        self.query_input.update(cx, |area, cx| {
            let old = area.text();
            if old != new_query {
                let caret = map_offset(area.selected_range().start, &query_edits);
                let (range, text) = covering_edit(&old, &new_query);
                area.replace_range(range, &text, window, cx);
                area.move_caret_to(caret, window, cx);
            }
        });
        let variables_edits = edit.variables_edits.clone();
        let new_variables = variables.to_string();
        self.variables_input.update(cx, |area, cx| {
            let old = area.text();
            if old != new_variables {
                let caret = map_offset(area.selected_range().start, &variables_edits)
                    .min(new_variables.len());
                let (range, text) = covering_edit(&old, &new_variables);
                area.replace_range(range, &text, window, cx);
                area.move_caret_to(caret, window, cx);
            }
        });
        self.explorer
            .update(cx, |explorer, cx| explorer.set_builder_error(None, cx));
        self.refresh_builder_now(cx);
    }

    fn show_builder_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.explorer.update(cx, |explorer, cx| {
            explorer.set_builder_error(Some(SharedString::from(message)), cx)
        });
    }
}
