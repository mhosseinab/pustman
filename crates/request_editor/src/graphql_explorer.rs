//! The GraphQL schema Explorer (PRD REQ-GQL-03, board "SPEC · GraphQL · Schema explorer
//! & query builder" 103:1528, Explorer column): the loaded schema as a tree — the root
//! operation types (Query / Mutation / Subscription), their fields with arguments and
//! return types, each field's arguments and its return type's fields — with a search
//! field over it and Enter inserting the selected field at the query editor's caret.
//!
//! States follow the board: "No schema yet" (the Fetch schema button), "Fetching"
//! (skeleton rows, a previously shown tree stays visible, dimmed), "Introspection
//! failed" (the reason in the error colour + Retry) and the loaded tree.
//!
//! Keyboard (board text): Up/Down move, Right expands (or steps into), Left collapses
//! (or steps out to the parent), Enter inserts at the caret, `/` focuses search, Down
//! from search enters the tree. The keys are actions bound in [`init`] against
//! [`EXPLORER_CONTEXT`] — a component's navigation gestures, bound in code like the
//! Collections tree's (`collections_panel::navigation`).
//!
//! An expanded field lists its ARGUMENTS (when it has any) and then what it RETURNS
//! (Figma 126:3714). Argument rows carry a `$`, an accent bar and a value box instead of
//! a checkbox; input-object arguments expand into their input fields. The group labels
//! are not selectable, so the arrow keys pass over them.
//!
//! `Decision:` a field with required arguments inserts them as operation-variable
//! placeholders, `country(code: $code)` — the shape the board's query shows; the user
//! declares the variable, and the builder writes the declarations.
//!
//! `Decision:` the rows are computed when the schema, the expansion or the search
//! changes and cached in [`GraphQlExplorer::rows`]; render only draws the visible slice
//! through `uniform_list`. Search keeps a field that matches (by name or return type)
//! or has a matching descendant among the expanded rows, plus its ancestors.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use api_model::ItemId;

use crate::graphql_builder_view::{
    ARGUMENT_GLYPH_PREFIX, BUILDER_BANNER_SELECTOR, BUILDER_CHECK_PREFIX, BuilderSelection,
    PARSE_ERROR_BANNER, path_of_key, typed_variable,
};
use crate::graphql_docs::{DocsEvent, GraphQlDocs};
use gpui::{
    Entity, EventEmitter, Focusable, KeyBinding, Role, ScrollStrategy, Stateful, Subscription,
    UniformListDecoration, UniformListScrollHandle, WeakEntity, uniform_list,
};
use http_engine::graphql_builder::SelectionPath;
use http_engine::graphql_schema::{Field, GraphQlSchema, InputValue, TypeKind};
use pustman_actions::graphql::ToggleSchemaExplorer;
use text_input::{TextInput, TextInputEvent};
use ui::prelude::*;
use workspace::pane_splits::{GRAPHQL_EXPLORER_WIDTH_DEFAULT, GraphQlExplorerLayout};

use crate::graphql_schema_bar::{FETCH_SCHEMA_SELECTOR, SCHEMA_STATUS_SELECTOR};

/// Test hook: the Explorer column.
pub const EXPLORER_SELECTOR: &str = "graphql-explorer";
/// Test hook: the body's own "Fetching schema…" line, drawn only without a schema line.
pub const FETCHING_LINE_SELECTOR: &str = "graphql-explorer-fetching-line";
/// How deep a search looks into folded fields.
const SEARCH_MAX_DEPTH: usize = 4;
/// Test hook: the Explorer's search field.
pub const EXPLORER_SEARCH_SELECTOR: &str = "graphql-explorer-search";
/// Test hook: the Explorer's Fetch schema / Retry button.
pub const EXPLORER_FETCH_SELECTOR: &str = "graphql-explorer-fetch";

/// Test hook: the Explorer's Cancel link while a fetch runs.
pub const EXPLORER_CANCEL_SELECTOR: &str = "graphql-explorer-cancel";
/// Test hook: the header button that hides (or the strip that shows) the column.
pub const EXPLORER_TOGGLE_SELECTOR: &str = "graphql-explorer-toggle";

/// Test hook: the section header pinned over the top of the scrolled tree.
pub const EXPLORER_STICKY_SECTION_SELECTOR: &str = "graphql-explorer-sticky-section";
/// Test hook: the header's Docs button.
pub const EXPLORER_DOCS_SELECTOR: &str = "graphql-explorer-docs";
/// Test hook: the handle on the panel's right border.
pub const EXPLORER_RESIZE_SELECTOR: &str = "graphql-explorer-resize";
/// Test hook: "Load from file…" after a failed fetch.
pub const EXPLORER_LOAD_FILE_SELECTOR: &str = "graphql-explorer-load-file";
/// Test hook prefix: a row's return type, followed by the row's key.
pub const EXPLORER_TYPE_PREFIX: &str = "graphql-explorer-type-";

/// The key context of the tree; [`init`] binds the arrows, Enter and `/` against it.
pub const EXPLORER_CONTEXT: &str = "GraphQlExplorer";
/// The key context of the search field's wrapper, where Down enters the tree.
pub const EXPLORER_SEARCH_CONTEXT: &str = "GraphQlExplorerSearch";

gpui::actions!(
    graphql_explorer,
    [
        /// Expands the selected field — or moves into its first child when expanded.
        Expand,
        /// Collapses the selected field — or moves the selection to its parent row.
        Collapse,
        /// Moves focus to the Explorer's search field.
        FocusSearch,
        /// Ticks or unticks the selected row's checkbox (the query builder).
        ToggleSelected,
    ]
);

/// Bind the Explorer's keys once per app. Bindings carry no modifiers, so a chord such
/// as ctrl-enter still reaches the editor's own actions.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(EXPLORER_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(EXPLORER_CONTEXT)),
        KeyBinding::new("right", Expand, Some(EXPLORER_CONTEXT)),
        KeyBinding::new("left", Collapse, Some(EXPLORER_CONTEXT)),
        KeyBinding::new("enter", Activate, Some(EXPLORER_CONTEXT)),
        KeyBinding::new("/", FocusSearch, Some(EXPLORER_CONTEXT)),
        KeyBinding::new("space", ToggleSelected, Some(EXPLORER_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(EXPLORER_SEARCH_CONTEXT)),
        // The panel's own fold key (Figma 110:8333), on the palette's action; bound in
        // code like the tree's keys, so the keymap files keep it palette-only.
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-shift-e"
            } else {
                "ctrl-shift-e"
            },
            ToggleSchemaExplorer,
            Some(crate::REQUEST_EDITOR_CONTEXT),
        ),
    ]);
}

// The row grid of Figma 110:8333: 24 px rows, 8 px left inset,
// 16 px per level, a 14 px chevron column, the hint and the type capped in width.
const ROW_HEIGHT_PX: f32 = 24.;
const ROW_LEFT_PX: f32 = 8.;
const INDENT_PX: f32 = 16.;
const CHEVRON_SLOT_PX: f32 = 14.;
const ARGS_HINT_MAX_PX: f32 = 90.;
const TYPE_MAX_PX: f32 = 150.;
/// What fits in [`TYPE_MAX_PX`] of the Small code font (about 7.2 px a character).
const TYPE_MAX_CHARS: usize = 20;
const HEADER_HEIGHT_PX: f32 = 32.;
const RAIL_WIDTH_PX: f32 = 32.;
const STATUS_DOT_PX: f32 = 6.;
const PIXELS_PER_DESIGN_REM: f32 = 16.;
const SKELETON_ROWS: usize = 6;
const SKELETON_NAME_WIDTHS_PX: [f32; 4] = [72., 120., 96., 140.];
const SKELETON_TYPE_WIDTH_PX: f32 = 56.;
/// The argument value box's fixed width (Figma 126:2768).
const ARGUMENT_VALUE_WIDTH_PX: f32 = 96.;
/// The accent bar down the left of an argument row.
const ARGUMENT_BAR_PX: f32 = 2.;
/// Test hook prefix: an argument row's value box, followed by the row's key.
pub const ARGUMENT_VALUE_PREFIX: &str = "graphql-builder-value-box-";
/// Test hook: the legend under the tree.
pub const EXPLORER_LEGEND_SELECTOR: &str = "graphql-explorer-legend";

/// What the Explorer asks of the GraphQL editor that mounts it.
#[derive(Clone, Debug, PartialEq)]
pub enum ExplorerEvent {
    /// Insert this text at the query editor's caret.
    Insert(String),
    /// Fetch (or retry fetching) the schema.
    FetchSchema,
    /// Stop the fetch in flight.
    CancelFetch,
    /// The column was hidden or shown.
    ToggledCollapsed,
    /// Tick or untick this path in the query.
    Toggle(SelectionPath),
    /// Give this argument the typed value, ticking it first if needed.
    ArgumentValue { path: SelectionPath, value: String },
    /// Load the schema from an introspection result saved as JSON.
    LoadSchemaFile,
}

/// How the schema line under the header reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemaLineTone {
    /// A schema is loaded: a green dot.
    Ready,
    /// No schema yet, or one is being fetched: a muted dot.
    Idle,
    /// The fetch failed: the error colour and an alert icon.
    Failed,
}

/// The schema line under the Explorer's header.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemaLine {
    pub text: SharedString,
    pub tone: SchemaLineTone,
}

/// Where the schema stands, as the Explorer shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum ExplorerState {
    NoSchema,
    Fetching,
    Failed(SharedString),
    Loaded,
}

/// One drawn row of the tree.
#[derive(Clone, Debug, PartialEq)]
pub enum ExplorerRow {
    /// A root operation type and how many root fields it has, read as "QUERY 4".
    Section { label: SharedString, count: usize },
    /// A field; `key` is its path, `Query/country/languages`.
    Field {
        key: SharedString,
        depth: usize,
        name: SharedString,
        args: SharedString,
        /// The short argument hint the row draws: names for up to two, else a count.
        hint: SharedString,
        ty: SharedString,
        expandable: bool,
        expanded: bool,
        insert: String,
    },
    /// The label over an expanded field's arguments or its return type's fields:
    /// "ARGUMENTS 1", "RETURNS User". Keyboard navigation skips it.
    Group {
        key: SharedString,
        depth: usize,
        title: SharedString,
        detail: SharedString,
    },
    /// An argument of an expanded field, or an input field of an expanded
    /// input-object argument (`Mutation/addComment(input.body)`).
    Argument {
        key: SharedString,
        depth: usize,
        name: SharedString,
        ty: SharedString,
        required: bool,
        /// An input-object argument: it expands into its input fields.
        expandable: bool,
        expanded: bool,
    },
}

impl ExplorerRow {
    fn key(&self) -> SharedString {
        match self {
            Self::Section { label, .. } => label.clone(),
            Self::Field { key, .. } | Self::Argument { key, .. } | Self::Group { key, .. } => {
                key.clone()
            }
        }
    }

    /// The row's text, as a screen reader and the tests read it.
    pub fn label(&self) -> String {
        match self {
            Self::Section { label, count } => format!("{label} {count}"),
            Self::Field { name, args, ty, .. } => format!("{name}{args}: {ty}"),
            Self::Argument { name, ty, .. } => format!("{name}: {ty} (argument)"),
            Self::Group { title, detail, .. } => format!("{title} {detail}"),
        }
    }

    /// Whether keyboard navigation and clicks can land on the row.
    fn selectable(&self) -> bool {
        !matches!(self, Self::Section { count: 0, .. } | Self::Group { .. })
    }

    fn depth(&self) -> usize {
        match self {
            Self::Section { .. } => 0,
            Self::Field { depth, .. }
            | Self::Argument { depth, .. }
            | Self::Group { depth, .. } => *depth,
        }
    }
}

fn is_required(argument: &InputValue) -> bool {
    argument.ty.kind == TypeKind::NonNull && argument.default_value.is_none()
}

/// What Enter inserts for `field`: its name and its required arguments as variables.
pub fn field_insertion(field: &Field) -> String {
    let required: Vec<String> = field
        .args
        .iter()
        .filter(|argument| is_required(argument))
        .map(|argument| format!("{0}: ${0}", argument.name))
        .collect();
    if required.is_empty() {
        field.name.clone()
    } else {
        format!("{}({})", field.name, required.join(", "))
    }
}

/// Where an insertion lands when the query editor never had a caret: inside the first
/// operation's selection set, on its blank line when it has one (`query {\n  \n}`), else
/// on a new line after its last selection. Returns the offset and the text to write
/// there. A document without a selection set gets the text at its end.
pub fn insertion_without_caret(query: &str, text: &str) -> (usize, String) {
    let Some(open) = query.find('{') else {
        return (query.len(), text.to_string());
    };
    let mut depth = 0usize;
    let mut close = None;
    for (offset, character) in query.char_indices().skip_while(|(i, _)| *i < open) {
        match character {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close = Some(offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = close else {
        return (query.len(), text.to_string());
    };
    let body = query.get(open + 1..close).unwrap_or_default();
    if body.trim().is_empty() {
        // The blank line before the closing brace keeps its indent.
        return match body.rfind('\n') {
            Some(newline)
                if body
                    .get(..newline)
                    .is_some_and(|above| above.contains('\n')) =>
            {
                (open + 1 + newline, text.to_string())
            }
            _ => (open + 1, format!("\n  {text}\n")),
        };
    }
    let last = open + 1 + body.trim_end().len();
    (last, format!("\n  {text}"))
}

/// The board's argument summary after a field name: `(code: ID!)`, `(filter: …)` when
/// there are several or an optional one would crowd the row.
fn args_summary(field: &Field) -> String {
    match field.args.as_slice() {
        [] => String::new(),
        [only] => format!("({}: {})", only.name, only.ty),
        [first, ..] => format!("({}: …)", first.name),
    }
}

/// The row's argument hint (Figma 110:8333): the names of up to two arguments,
/// `(id, handle)`, else their count, `(7 args)`.
pub fn args_hint(field: &Field) -> String {
    match field.args.as_slice() {
        [] => String::new(),
        [only] => format!("({})", only.name),
        [first, second] => format!("({}, {})", first.name, second.name),
        more => format!("({} args)", more.len()),
    }
}

/// `ty` cut to at most `max_chars` characters, never inside a word: the cut falls at
/// the last word boundary that fits (a camel-case hump, `_`, or punctuation such as
/// `!` and `]`) and ends in "…". A type that fits comes back whole; one whose first
/// word alone overflows is cut after that word's capital run as a last resort.
pub fn fit_type_name(ty: &str, max_chars: usize) -> String {
    let chars: Vec<char> = ty.chars().collect();
    if chars.len() <= max_chars {
        return ty.to_string();
    }
    let budget = max_chars.saturating_sub(1);
    // A boundary is an index `i` where a new word starts: before an uppercase letter
    // that follows a lowercase one or a digit, or after a non-alphanumeric character.
    let boundary = (1..=budget.min(chars.len()))
        .rev()
        .find(|&index| {
            let (Some(before), Some(at)) = (chars.get(index - 1), chars.get(index)) else {
                return false;
            };
            (at.is_uppercase() && (before.is_lowercase() || before.is_ascii_digit()))
                || !before.is_alphanumeric()
                || !at.is_alphanumeric()
        })
        .unwrap_or(budget);
    let mut fitted: String = chars.iter().take(boundary).collect();
    fitted.push('…');
    fitted
}

/// The schema Explorer of one GraphQL tab.
pub struct GraphQlExplorer {
    focus_handle: FocusHandle,
    search: Entity<TextInput>,
    schema: Option<Arc<GraphQlSchema>>,
    state: ExplorerState,
    expanded: BTreeSet<String>,
    rows: Vec<ExplorerRow>,
    /// The selected row, by key, so it survives rebuilds.
    selected: Option<SharedString>,
    /// The row under the pointer, by key; cleared when the selection moves.
    hovered: Option<SharedString>,
    /// How deep the current search looks into folded fields (see `rebuild`).
    search_depth: usize,
    scroll: UniformListScrollHandle,
    /// The column is hidden down to a strip that reopens it.
    collapsed: bool,
    /// The Docs column for the selection; the editor draws it beside the tree.
    docs: Entity<GraphQlDocs>,
    /// The selection key the Docs last showed, so a rebuild keeps a followed link.
    docs_key: Option<SharedString>,
    /// Whether the Docs column is drawn; only the header's Docs button changes it.
    docs_open: bool,
    /// The root sections folded away, by label (`MUTATION`).
    folded_sections: BTreeSet<String>,
    /// A search is narrowing the rows; it shows matches inside folded sections.
    filtering: bool,
    /// The request whose Docs and section folds these are, kept for the session.
    request_id: Option<ItemId>,
    /// What the query selects; drives the checkboxes.
    builder: BuilderSelection,
    /// Why the last builder change was refused, shown over the tree.
    builder_error: Option<SharedString>,
    /// The selected argument row's inline value box.
    argument_value: Entity<TextInput>,
    /// The argument row the value box edits.
    value_key: Option<SharedString>,
    /// What was typed for each argument row, by key.
    argument_texts: BTreeMap<SharedString, String>,
    /// The value last sent to the editor for each argument row, by key.
    committed_texts: BTreeMap<SharedString, String>,
    /// The schema line under the header, as the editor last set it.
    schema_line: Option<SchemaLine>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ExplorerEvent> for GraphQlExplorer {}

impl GraphQlExplorer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder(SharedString::new_static("Search fields and types  /"))
                .in_field_box()
        });
        search.read(cx).focus_handle(cx).tab_stop(true);
        let argument_value = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder(SharedString::new_static("value"))
                .with_content_font()
                .in_field_box()
        });
        // Tab from the tree reaches the selected argument's value box.
        argument_value.read(cx).focus_handle(cx).tab_stop(true);
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, TextInputEvent::Changed) {
                    this.rebuild(cx);
                }
            }),
            cx.subscribe(&argument_value, |this, input, event, cx| match event {
                TextInputEvent::Changed => {
                    let text = input.read(cx).text();
                    let color = argument_value_color(&text, cx);
                    input.update(cx, |input, cx| input.set_text_color(color, cx));
                    this.argument_value_changed(text, cx);
                }
                TextInputEvent::Submitted => this.commit_argument_value(cx),
            }),
            cx.on_blur(
                &argument_value.read(cx).focus_handle(cx),
                window,
                |this, _window, cx| this.commit_argument_value(cx),
            ),
            cx.observe_global::<GraphQlExplorerLayout>(|this, cx| {
                let collapsed = GraphQlExplorerLayout::get(cx).collapsed;
                if this.collapsed != collapsed {
                    this.collapsed = collapsed;
                    cx.emit(ExplorerEvent::ToggledCollapsed);
                }
                cx.notify();
            }),
        ];
        let docs = cx.new(GraphQlDocs::new);
        let mut subscriptions = subscriptions;
        subscriptions.push(cx.subscribe(&docs, |this, _, event, cx| match event {
            DocsEvent::SetArgumentValue { key, value } => {
                this.set_argument_text(key.clone(), value.clone(), cx)
            }
        }));
        let session = ExplorerSession::default();
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            search,
            schema: None,
            state: ExplorerState::NoSchema,
            expanded: BTreeSet::new(),
            rows: Vec::new(),
            selected: None,
            hovered: None,
            search_depth: 1,
            scroll: UniformListScrollHandle::new(),
            collapsed: GraphQlExplorerLayout::get(cx).collapsed,
            docs,
            docs_key: None,
            docs_open: session.docs_open,
            folded_sections: session.folded_sections,
            filtering: false,
            request_id: None,
            builder: BuilderSelection::default(),
            builder_error: None,
            argument_value,
            value_key: None,
            argument_texts: BTreeMap::new(),
            committed_texts: BTreeMap::new(),
            schema_line: None,
            _subscriptions: subscriptions,
        }
    }

    /// Show `schema` in `state`; a fetch keeps the previous tree, dimmed.
    pub fn set_schema(
        &mut self,
        schema: Option<Arc<GraphQlSchema>>,
        state: ExplorerState,
        cx: &mut Context<Self>,
    ) {
        let same_schema = match (&self.schema, &schema) {
            (Some(shown), Some(next)) => Arc::ptr_eq(shown, next),
            (None, None) => true,
            _ => false,
        };
        if same_schema && self.state == state {
            return;
        }
        if !same_schema {
            self.expanded.clear();
            self.selected = None;
        }
        self.schema = schema;
        self.state = state;
        let docs_schema = self.schema.clone();
        self.docs
            .update(cx, |docs, cx| docs.set_schema(docs_schema, cx));
        if !same_schema {
            self.docs_key = None;
        }
        self.rebuild(cx);
    }

    pub fn state(&self) -> &ExplorerState {
        &self.state
    }

    /// The drawn rows, top to bottom.
    pub fn rows(&self) -> &[ExplorerRow] {
        &self.rows
    }

    /// The selected row's index in [`Self::rows`].
    pub fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|row| &row.key() == selected)
    }

    /// The Docs column for the selected row.
    pub fn docs(&self) -> &Entity<GraphQlDocs> {
        &self.docs
    }

    /// Point the Docs at the selection. `force` (an explicit select) resets Docs even
    /// when the key is unchanged; a rebuild keeps a followed link.
    fn sync_docs(&mut self, force: bool, cx: &mut Context<Self>) {
        if !force && self.docs_key == self.selected {
            return;
        }
        self.docs_key = self.selected.clone();
        let key = self.selected.clone();
        let value = key
            .as_ref()
            .and_then(|key| self.argument_texts.get(key))
            .cloned()
            .unwrap_or_default();
        self.docs.update(cx, |docs, cx| {
            docs.show_explorer_key(key.as_ref().map(|key| key.as_ref()), cx);
            docs.set_argument_value(value, cx);
        });
    }

    pub fn search_input(&self) -> &Entity<TextInput> {
        &self.search
    }

    /// Whether the column is hidden down to its reopen strip.
    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    /// Fold the panel to its rail or open it; the fold is app-wide and persisted
    /// ([`GraphQlExplorerLayout`]).
    pub fn set_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        let layout = GraphQlExplorerLayout::get(cx);
        GraphQlExplorerLayout::set(
            GraphQlExplorerLayout {
                collapsed,
                ..layout
            },
            cx,
        );
        if self.collapsed != collapsed {
            self.collapsed = collapsed;
            cx.emit(ExplorerEvent::ToggledCollapsed);
            cx.notify();
        }
    }

    /// Set the schema line under the header.
    pub fn set_schema_line(&mut self, line: Option<SchemaLine>, cx: &mut Context<Self>) {
        if self.schema_line != line {
            self.schema_line = line;
            cx.notify();
        }
    }

    /// The schema line under the header.
    pub fn schema_line(&self) -> Option<&SchemaLine> {
        self.schema_line.as_ref()
    }

    /// Adopt the Docs and section folds this session last left on `request_id`.
    pub fn set_request(&mut self, request_id: ItemId, cx: &mut Context<Self>) {
        self.request_id = Some(request_id);
        let session = cx
            .try_global::<ExplorerSessions>()
            .and_then(|sessions| sessions.0.get(&request_id).cloned())
            .unwrap_or_default();
        self.docs_open = session.docs_open;
        self.folded_sections = session.folded_sections;
        self.rebuild(cx);
    }

    fn remember_session(&self, cx: &mut Context<Self>) {
        if let Some(request_id) = self.request_id {
            let session = ExplorerSession {
                docs_open: self.docs_open,
                folded_sections: self.folded_sections.clone(),
            };
            cx.default_global::<ExplorerSessions>()
                .0
                .insert(request_id, session);
        }
    }

    /// Whether the Docs column is open.
    pub fn docs_open(&self) -> bool {
        self.docs_open
    }

    /// Open or close the Docs column. Opening shows the selected row, resetting a
    /// followed link; while open the Docs follow the selection.
    pub fn set_docs_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.docs_open = open;
        if open {
            self.sync_docs(true, cx);
        }
        self.remember_session(cx);
        cx.notify();
    }

    /// Whether the root section `label` (`MUTATION`) shows its fields: it has some, and
    /// it is unfolded or a search is looking inside it.
    pub fn section_open(&self, label: &str, count: usize) -> bool {
        count > 0 && (self.filtering || !self.folded_sections.contains(label))
    }

    /// Fold or unfold the root section `label`; remembered per request.
    pub fn set_section_open(&mut self, label: &str, open: bool, cx: &mut Context<Self>) {
        if open {
            self.folded_sections.remove(label);
        } else {
            self.folded_sections.insert(label.to_string());
        }
        self.remember_session(cx);
        self.rebuild(cx);
    }

    /// Select the section header at `index` and fold or unfold it.
    fn toggle_section(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(ExplorerRow::Section { label, count }) = self.rows.get(index).cloned() else {
            return;
        };
        if count == 0 {
            return;
        }
        self.select_index(index, cx);
        let open = self.section_open(&label, count);
        self.set_section_open(&label, !open, cx);
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).text().trim().to_lowercase()
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.filtering = !query.is_empty();
        // The shallowest matches win: a search looks one level deeper into folded
        // fields only while nothing nearer matches.
        let mut rows = Vec::new();
        for depth in 1..=SEARCH_MAX_DEPTH {
            self.search_depth = depth;
            rows = self.search_rows(&query);
            let found = rows
                .iter()
                .any(|row| matches!(row, ExplorerRow::Field { .. }));
            if query.is_empty() || found {
                break;
            }
        }
        self.rows = rows;
        if self.selected_index().is_none() {
            self.selected = self.surviving_ancestor().or_else(|| {
                self.rows
                    .iter()
                    .find(|row| matches!(row, ExplorerRow::Field { .. }))
                    .map(ExplorerRow::key)
            });
        }
        self.sync_docs(false, cx);
        self.sync_value_input(cx);
        cx.notify();
    }

    /// The tree's rows for `query`, looking into folded fields down to
    /// `self.search_depth`.
    fn search_rows(&self, query: &str) -> Vec<ExplorerRow> {
        let mut rows = Vec::new();
        if let Some(schema) = self.schema.clone() {
            let roots = [
                ("QUERY", "Query", schema.query_type.as_deref()),
                ("MUTATION", "Mutation", schema.mutation_type.as_deref()),
                (
                    "SUBSCRIPTION",
                    "Subscription",
                    schema.subscription_type.as_deref(),
                ),
            ];
            for (label, root, type_name) in roots {
                let root_type = type_name.unwrap_or_default();
                let fields = type_name
                    .and_then(|name| schema.type_named(name))
                    .map(|ty| ty.fields.as_slice())
                    .unwrap_or_default();
                let mut children = Vec::new();
                let mut count = 0;
                for field in fields {
                    let before = children.len();
                    let mut path_types = vec![root_type.to_string()];
                    self.push_field(&schema, field, root, query, &mut path_types, &mut children);
                    if children.len() > before {
                        count += 1;
                    }
                }
                let open = self.section_open(label, count);
                rows.push(ExplorerRow::Section {
                    label: SharedString::new_static(label),
                    count,
                });
                if open {
                    rows.extend(children);
                }
            }
        }
        rows
    }

    /// The nearest ancestor of the vanished selection still drawn: a collapse or a
    /// search that hides the selected row leaves the selection on its field, not on
    /// an unrelated first row. Keys are paths (`Query/country/capital`, an argument
    /// `Query/country(code)`), so an ancestor is a key prefix.
    fn surviving_ancestor(&self) -> Option<SharedString> {
        let mut key = self.selected.as_ref()?.to_string();
        loop {
            let open = key.rfind('(');
            let dot = key
                .rfind('.')
                .filter(|dot| open.is_some_and(|open| *dot > open));
            match (key.ends_with(')'), dot) {
                // An input field steps out to the argument holding it.
                (true, Some(dot)) => {
                    key.truncate(dot);
                    key.push(')');
                }
                (true, None) => key.truncate(open?),
                _ => key.truncate(key.rfind('/')?),
            }
            if let Some(row) = self.rows.iter().find(|row| row.key().as_ref() == key) {
                return Some(row.key());
            }
        }
    }

    /// Push `field` and, when expanded, its arguments and its type's fields. Under a
    /// search, only a matching field or the ancestor of one is pushed.
    fn push_field(
        &self,
        schema: &GraphQlSchema,
        field: &Field,
        parent: &str,
        query: &str,
        path_types: &mut Vec<String>,
        rows: &mut Vec<ExplorerRow>,
    ) {
        // The path holds the root type and every type above this field.
        let depth = path_types.len();
        let key = format!("{parent}/{}", field.name);
        let ty = field.ty.to_string();
        let child_fields = field
            .ty
            .named_type()
            .and_then(|name| schema.type_named(name))
            .map(|ty| ty.fields.as_slice())
            .unwrap_or_default();
        let expandable = !child_fields.is_empty() || !field.args.is_empty();
        let opened = expandable && self.expanded.contains(&key);
        let named = field.ty.named_type().unwrap_or_default();
        // A search looks inside folded fields too, but never re-enters a type already
        // on the path (schemas are cyclic: Country.continent.countries…).
        let searched = !query.is_empty()
            && expandable
            && depth < self.search_depth
            && !path_types.iter().any(|seen| seen == named);
        let mut children = Vec::new();
        if opened || searched {
            let mut arguments = Vec::new();
            for argument in &field.args {
                self.push_argument(
                    schema,
                    argument,
                    &format!("{key}({}", argument.name),
                    depth + 1,
                    query,
                    &mut Vec::new(),
                    &mut arguments,
                );
            }
            if !arguments.is_empty() {
                let count = arguments
                    .iter()
                    .filter(|row| row.depth() == depth + 1)
                    .count();
                children.push(ExplorerRow::Group {
                    key: format!("{key}#arguments").into(),
                    depth: depth + 1,
                    title: SharedString::new_static("ARGUMENTS"),
                    detail: count.to_string().into(),
                });
                children.append(&mut arguments);
            }
            path_types.push(named.to_string());
            let mut fields = Vec::new();
            for child in child_fields {
                self.push_field(schema, child, &key, query, path_types, &mut fields);
            }
            path_types.pop();
            if !fields.is_empty() {
                children.push(ExplorerRow::Group {
                    key: format!("{key}#returns").into(),
                    depth: depth + 1,
                    title: SharedString::new_static("RETURNS"),
                    detail: named.to_string().into(),
                });
                children.append(&mut fields);
            }
        }
        let matches = query.is_empty()
            || field.name.to_lowercase().contains(query)
            || ty.to_lowercase().contains(query);
        if !matches && children.is_empty() {
            return;
        }
        let expanded = opened || (searched && !children.is_empty());
        if !expanded {
            children.clear();
        }
        rows.push(ExplorerRow::Field {
            key: key.into(),
            depth,
            name: field.name.clone().into(),
            args: args_summary(field).into(),
            hint: args_hint(field).into(),
            ty: ty.into(),
            expandable,
            expanded,
            insert: field_insertion(field),
        });
        rows.extend(children);
    }

    /// Push the argument (or input field) whose key is `open_key` + `)` and, when it is
    /// an expanded input object, its input fields. `seen` holds the input types above
    /// it, so a recursive input type stops instead of nesting forever.
    #[allow(clippy::too_many_arguments)]
    fn push_argument(
        &self,
        schema: &GraphQlSchema,
        argument: &InputValue,
        open_key: &str,
        depth: usize,
        query: &str,
        seen: &mut Vec<String>,
        rows: &mut Vec<ExplorerRow>,
    ) {
        let key = format!("{open_key})");
        let ty = argument.ty.to_string();
        let named = argument.ty.named_type().unwrap_or_default();
        let input_fields = schema
            .type_named(named)
            .filter(|ty| ty.kind == TypeKind::InputObject)
            .map(|ty| ty.input_fields.as_slice())
            .unwrap_or_default();
        let expandable = !input_fields.is_empty() && !seen.iter().any(|seen| seen == named);
        let expanded = expandable && self.expanded.contains(&key);
        let mut children = Vec::new();
        if expanded {
            seen.push(named.to_string());
            for input in input_fields {
                self.push_argument(
                    schema,
                    input,
                    &format!("{open_key}.{}", input.name),
                    depth + 1,
                    query,
                    seen,
                    &mut children,
                );
            }
            seen.pop();
        }
        let matches = query.is_empty()
            || argument.name.to_lowercase().contains(query)
            || ty.to_lowercase().contains(query);
        if !matches && children.is_empty() {
            return;
        }
        rows.push(ExplorerRow::Argument {
            key: key.into(),
            depth,
            name: argument.name.clone().into(),
            ty: ty.into(),
            required: is_required(argument),
            expandable,
            expanded,
        });
        rows.extend(children);
    }

    /// The row under the pointer, if it is not the selected one.
    pub fn hovered_row(&self) -> Option<&SharedString> {
        self.hovered
            .as_ref()
            .filter(|key| self.selected.as_ref() != Some(*key))
    }

    fn set_hovered(&mut self, key: &SharedString, hovered: bool, cx: &mut Context<Self>) {
        let next = if hovered {
            Some(key.clone())
        } else if self.hovered.as_ref() == Some(key) {
            None
        } else {
            return;
        };
        if self.hovered != next {
            self.hovered = next;
            cx.notify();
        }
    }

    fn select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(index) {
            self.hovered = None;
            self.selected = Some(row.key());
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
            self.sync_docs(true, cx);
            self.sync_value_input(cx);
            cx.notify();
        }
    }

    /// Move the selection by `delta` rows, skipping empty section headings.
    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let mut index = self.selected_index().map_or(-1, |index| index as isize);
        loop {
            index += delta;
            let Some(row) = usize::try_from(index).ok().and_then(|i| self.rows.get(i)) else {
                return;
            };
            if row.selectable() {
                break;
            }
        }
        if let Ok(index) = usize::try_from(index) {
            self.select_index(index, cx);
        }
    }

    fn expand_selected(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let Some(row) = self.rows.get(index).cloned() else {
            return;
        };
        if let ExplorerRow::Section { label, count } = &row {
            let open = self.section_open(label, *count);
            match (open, expand) {
                (true, true) => self.move_selection(1, cx),
                (open, expand) if *count > 0 && open != expand => {
                    self.set_section_open(label, expand, cx)
                }
                _ => {}
            }
            return;
        }
        match (&row, expand) {
            (
                ExplorerRow::Field {
                    key,
                    expandable: true,
                    expanded: false,
                    ..
                },
                true,
            ) => {
                self.expanded.insert(key.to_string());
                self.rebuild(cx);
            }
            (
                ExplorerRow::Argument {
                    key,
                    expandable: true,
                    expanded: false,
                    ..
                },
                true,
            ) => {
                self.expanded.insert(key.to_string());
                self.rebuild(cx);
            }
            (
                ExplorerRow::Field { expanded: true, .. }
                | ExplorerRow::Argument { expanded: true, .. },
                true,
            ) => self.move_selection(1, cx),
            (
                ExplorerRow::Argument {
                    key,
                    expanded: true,
                    ..
                },
                false,
            ) => {
                self.expanded.remove(key.as_ref());
                self.rebuild(cx);
            }
            (
                ExplorerRow::Field {
                    key,
                    expanded: true,
                    ..
                },
                false,
            ) => {
                self.expanded.remove(key.as_ref());
                self.rebuild(cx);
            }
            (_, false) => {
                // Step out to the parent row: the nearest shallower row above.
                let depth = row.depth();
                let parent = self.rows.get(..index).and_then(|above| {
                    above
                        .iter()
                        .rposition(|candidate| candidate.depth() < depth && candidate.selectable())
                });
                if let Some(parent) = parent {
                    self.select_index(parent, cx);
                }
            }
            _ => {}
        }
    }

    fn toggle_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if matches!(self.rows.get(index), Some(ExplorerRow::Section { .. })) {
            self.toggle_section(index, cx);
            return;
        }
        if !self.rows.get(index).is_some_and(ExplorerRow::selectable) {
            return;
        }
        self.select_index(index, cx);
        if let Some(
            ExplorerRow::Field {
                key,
                expandable: true,
                expanded,
                ..
            }
            | ExplorerRow::Argument {
                key,
                expandable: true,
                expanded,
                ..
            },
        ) = self.rows.get(index)
        {
            let key = key.to_string();
            if *expanded {
                self.expanded.remove(&key);
            } else {
                self.expanded.insert(key);
            }
            self.rebuild(cx);
        }
    }

    /// Ask the editor to insert the selected row at the query caret.
    pub fn insert_selected(&mut self, cx: &mut Context<Self>) {
        let text = match self.selected_index().and_then(|index| self.rows.get(index)) {
            Some(ExplorerRow::Field { insert, .. }) => insert.clone(),
            Some(ExplorerRow::Argument { name, .. }) => format!("{name}: ${name}"),
            _ => return,
        };
        cx.emit(ExplorerEvent::Insert(text));
    }

    /// Whether the keyboard is in the argument value box, where Up and Down belong to
    /// the text being typed, not the tree.
    fn typing_argument_value(&self, window: &Window, cx: &App) -> bool {
        self.argument_value
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing_argument_value(window, cx) {
            cx.propagate();
            return;
        }
        if self.search.read(cx).focus_handle(cx).is_focused(window) {
            if !self.rows.is_empty() {
                window.focus(&self.focus_handle, cx);
            }
            return;
        }
        self.move_selection(1, cx);
    }

    fn select_previous(&mut self, _: &SelectPrevious, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing_argument_value(window, cx) {
            cx.propagate();
            return;
        }
        self.move_selection(-1, cx);
    }

    fn expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        self.expand_selected(true, cx);
    }

    fn collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        self.expand_selected(false, cx);
    }

    /// Enter: insert the selected field, or fold or unfold the selected section.
    fn activate(&mut self, _: &Activate, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.selected_section() {
            self.toggle_section(index, cx);
            return;
        }
        self.insert_selected(cx);
    }

    /// The selected row's index when it is a section header.
    fn selected_section(&self) -> Option<usize> {
        self.selected_index()
            .filter(|index| matches!(self.rows.get(*index), Some(ExplorerRow::Section { .. })))
    }

    /// Space: tick or untick the selected row. In the value box Space is typed text.
    fn toggle_selected(&mut self, _: &ToggleSelected, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
            return;
        }
        if let Some(index) = self.selected_section() {
            self.toggle_section(index, cx);
            return;
        }
        if let Some(key) = self
            .selected_index()
            .and_then(|index| self.rows.get(index))
            .map(ExplorerRow::key)
        {
            self.toggle_check(&key, cx);
        }
    }

    /// Ask the editor to tick or untick the row `key`, unless the query is unparseable.
    /// By key, not index: the rows may have been rebuilt since the click was wired.
    fn toggle_check(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.builder.is_unparseable() {
            return;
        }
        // An input field is part of its argument's value, not a selection of its own.
        if let Some(path) = path_of_key(key).filter(|path| {
            !path
                .argument
                .as_deref()
                .is_some_and(|name| name.contains('.'))
        }) {
            cx.emit(ExplorerEvent::Toggle(path));
        }
    }

    /// Follow what the query selects (the editor re-parses it on edits).
    pub fn set_builder_selection(&mut self, selection: BuilderSelection, cx: &mut Context<Self>) {
        let selection = self.builder.followed_by(selection);
        if self.builder != selection {
            self.builder = selection;
            if !self.builder.is_unparseable() {
                self.builder_error = None;
            }
            cx.notify();
        }
    }

    /// Show (or clear) why the builder refused a change.
    pub fn set_builder_error(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        if self.builder_error != error {
            self.builder_error = error;
            cx.notify();
        }
    }

    /// Whether the checkboxes are disabled (the query does not parse).
    pub fn checks_disabled(&self) -> bool {
        self.builder.is_unparseable()
    }

    pub fn builder_selection(&self) -> &BuilderSelection {
        &self.builder
    }

    /// The checkbox of the row with `key`; `None` for rows without one.
    pub fn check_state(&self, key: &str) -> Option<ToggleState> {
        let path = path_of_key(key)?;
        Some(self.builder.check_state(self.schema.as_deref(), &path))
    }

    /// The selected argument row's inline value box.
    pub fn argument_value_input(&self) -> &Entity<TextInput> {
        &self.argument_value
    }

    /// Point the value box at the selected argument row, with what was typed there.
    fn sync_value_input(&mut self, cx: &mut Context<Self>) {
        let key = self
            .selected_index()
            .and_then(|index| self.rows.get(index))
            .filter(|row| {
                matches!(
                    row,
                    ExplorerRow::Argument {
                        expandable: false,
                        ..
                    }
                )
            })
            .map(ExplorerRow::key);
        if key == self.value_key {
            return;
        }
        self.commit_argument_value(cx);
        let text = key
            .as_ref()
            .and_then(|key| self.argument_texts.get(key))
            .cloned()
            .unwrap_or_default();
        self.value_key = key;
        let color = argument_value_color(&text, cx);
        self.argument_value.update(cx, |input, cx| {
            input.set_text(&text, cx);
            input.set_text_color(color, cx);
        });
    }

    fn argument_value_changed(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(key) = self.value_key.clone() {
            if self.docs_key.as_ref() == Some(&key) {
                let shown = text.clone();
                self.docs
                    .update(cx, |docs, cx| docs.set_argument_value(shown, cx));
            }
            self.argument_texts.insert(key, text);
            cx.notify();
        }
    }

    /// Give argument row `key` the value `text` and send it, as Enter in its box would.
    pub fn set_argument_text(&mut self, key: SharedString, text: String, cx: &mut Context<Self>) {
        self.argument_texts.insert(key.clone(), text.clone());
        if self.value_key.as_ref() == Some(&key) {
            self.argument_value
                .update(cx, |input, cx| input.set_text(&text, cx));
        }
        self.commit_value_of(key, cx);
        cx.notify();
    }

    /// The value typed for argument row `key`.
    pub fn argument_text(&self, key: &str) -> Option<&str> {
        self.argument_texts.get(key).map(String::as_str)
    }

    /// Enter, blur or moving to another row: send the typed value once, so the tick
    /// and its value land as one undo step rather than one per keystroke.
    fn commit_argument_value(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.value_key.clone() {
            self.commit_value_of(key, cx);
        }
    }

    fn commit_value_of(&mut self, key: SharedString, cx: &mut Context<Self>) {
        let text = self.argument_texts.get(&key).cloned().unwrap_or_default();
        if self.committed_texts.get(&key) == Some(&text)
            || (text.is_empty() && !self.committed_texts.contains_key(&key))
        {
            return;
        }
        self.committed_texts.insert(key.clone(), text.clone());
        if let Some(path) = path_of_key(&key) {
            cx.emit(ExplorerEvent::ArgumentValue { path, value: text });
        }
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.search.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    fn render_row(
        &self,
        index: usize,
        focused: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_row_as(index, focused, false, window, cx)
    }

    /// A row of the tree; `sticky` draws a section header again pinned over the top of
    /// the list, under its own id.
    fn render_row_as(
        &self,
        index: usize,
        focused: bool,
        sticky: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(index) else {
            return div().into_any_element();
        };
        let key = row.key();
        let selected = self.selected.as_ref() == Some(&key);
        let depth = row.depth();
        // `Decision:` argument rows keep the 24 px of the others, not Figma's 26 px:
        // `uniform_list` measures one row and gives every row its height.
        let height = ROW_HEIGHT_PX;
        let id_prefix = if sticky {
            "graphql-explorer-sticky"
        } else {
            "graphql-explorer-row"
        };
        let base = h_flex()
            .id(ElementId::Name(format!("{id_prefix}-{key}").into()))
            .debug_selector(move || {
                if sticky {
                    EXPLORER_STICKY_SECTION_SELECTOR.to_string()
                } else {
                    format!("graphql-explorer-row-{index}")
                }
            })
            .relative()
            .h(px_to_rems(height))
            .w_full()
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base06.rems(cx))
            .pl(px_to_rems(row_indent_px(depth)))
            .pr(DynamicSpacing::Base10.rems(cx))
            .aria_label(self.row_accessible_label(row))
            .border_1()
            .border_color(cx.theme().colors().border_transparent)
            .children(indent_guides(depth, cx));
        match row {
            ExplorerRow::Section { label, count } => self
                .render_section(
                    base,
                    index,
                    key.clone(),
                    label,
                    *count,
                    selected,
                    focused,
                    cx,
                )
                .when(index > 0 && !sticky, |row| {
                    // The divider above every section after the first.
                    row.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px_to_rems(1.))
                            .bg(cx.theme().colors().border_variant),
                    )
                })
                .into_any_element(),
            ExplorerRow::Field {
                name,
                hint,
                ty,
                expandable,
                expanded,
                ..
            } => self
                .row_frame(base, index, key.clone(), selected, focused, cx)
                .when(*expandable, |row| row.aria_expanded(*expanded))
                .child(chevron_slot(expandable.then_some(*expanded)))
                .children(self.render_check(&key, name, cx))
                .child(
                    div()
                        .flex_none()
                        .child(Label::new(name.clone()).size(LabelSize::Small)),
                )
                // The arguments are listed under the open field; the hint would repeat them.
                .when(!hint.is_empty() && !*expanded, |row| {
                    row.child(
                        div()
                            .min_w_0()
                            .max_w(px_to_rems(ARGS_HINT_MAX_PX))
                            .overflow_hidden()
                            .child(
                                Label::new(hint.clone())
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .truncate(),
                            ),
                    )
                })
                .child(div().flex_1())
                .child(type_label(&key, ty))
                .into_any_element(),
            ExplorerRow::Argument {
                name,
                ty,
                required,
                expandable,
                expanded,
                ..
            } => {
                let colors = cx.theme().colors();
                let shown_type = ty.strip_suffix('!').unwrap_or(ty);
                // The tint goes on first, so the selected and hover fills win over it.
                let row = self
                    .row_frame(
                        base.bg(colors.ghost_element_hover),
                        index,
                        key.clone(),
                        selected,
                        focused,
                        cx,
                    )
                    .when(*expandable, |row| row.aria_expanded(*expanded))
                    .child(argument_bar(depth, cx))
                    .child(chevron_slot(expandable.then_some(*expanded)))
                    .child(argument_glyph(&key, cx))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .child(code_label(name.clone(), syntax_key_color(cx))),
                    )
                    // The type and its `!` take only the room the name leaves, so the
                    // type truncates first and the name only once the type is gone.
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(DynamicSpacing::Base02.rems(cx))
                            .child(
                                div()
                                    .id(ElementId::Name(SharedString::from(format!(
                                        "{EXPLORER_TYPE_PREFIX}{key}"
                                    ))))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .tooltip(Tooltip::text(ty.clone()).builder())
                                    .child(code_label(
                                        SharedString::from(shown_type.to_string()),
                                        Color::Muted,
                                    )),
                            )
                            .when(*required, |types| {
                                types.child(
                                    div().flex_none().child(code_label(
                                        SharedString::new_static("!"),
                                        Color::Error,
                                    )),
                                )
                            }),
                    );
                if *expandable {
                    row.into_any_element()
                } else {
                    row.child(self.render_argument_value(&key, name, selected, window, cx))
                        .into_any_element()
                }
            }
            ExplorerRow::Group { title, detail, .. } => {
                let detail_color = if title.as_ref() == "RETURNS" {
                    Color::Accent
                } else {
                    Color::Muted
                };
                base.role(Role::Heading)
                    .child(chevron_slot(None))
                    .child(
                        div().flex_none().child(
                            Label::new(title.clone())
                                .size(LabelSize::XSmall)
                                .weight(gpui::FontWeight::SEMIBOLD)
                                .color(Color::Muted),
                        ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .child(code_label(detail.clone(), detail_color)),
                    )
                    .into_any_element()
            }
        }
    }

    /// The row's builder checkbox: ticked, partial or off; disabled while the query
    /// does not parse. The tick or dash carries the state, not only the fill.
    fn render_check(
        &self,
        key: &SharedString,
        name: &SharedString,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.check_state(key)?;
        let selector = format!("{BUILDER_CHECK_PREFIX}{key}");
        let explorer = cx.entity();
        let toggled_key = key.clone();
        let label = match state {
            ToggleState::Selected => format!("{name} is in the query"),
            ToggleState::Indeterminate => format!("{name} is in the query, partly selected"),
            ToggleState::Unselected => format!("Add {name} to the query"),
        };
        Some(
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "{selector}-cell"
                ))))
                .debug_selector(move || selector.clone())
                .flex_none()
                // The row's own click expands; a click on the box only ticks.
                .on_click(|_event, _window, cx| cx.stop_propagation())
                .child(
                    Toggle::new(
                        ElementId::Name(SharedString::from(format!("{BUILDER_CHECK_PREFIX}{key}"))),
                        label,
                        state,
                    )
                    .label_hidden()
                    .disabled(self.builder.is_unparseable())
                    .on_change(move |_state, _window, cx| {
                        explorer.update(cx, |this, cx| this.toggle_check(&toggled_key, cx))
                    }),
                )
                .into_any_element(),
        )
    }

    /// An argument's value: the box on the selected row, what was typed elsewhere.
    fn render_argument_value(
        &self,
        key: &SharedString,
        name: &SharedString,
        selected: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors();
        let selector = format!("{ARGUMENT_VALUE_PREFIX}{key}");
        let frame = field_box(&self.argument_value.focus_handle(cx), window, cx)
            .id(ElementId::Name(SharedString::from(format!(
                "graphql-builder-value-{key}"
            ))))
            .debug_selector(move || selector.clone())
            .aria_label(SharedString::from(format!("Value of the {name} argument")))
            // The row's click focuses the tree; a click in the box keeps the box focused.
            .on_click(|_event, _window, cx| cx.stop_propagation())
            // A fixed width: in deep nesting the name gives way, never the box.
            .flex_none()
            .w(px_to_rems(ARGUMENT_VALUE_WIDTH_PX))
            .overflow_hidden()
            .bg(colors.editor_background);
        if selected && self.value_key.as_ref() == Some(key) {
            return frame
                .child(div().flex_1().min_w_0().child(self.argument_value.clone()))
                .into_any_element();
        }
        let text = self.argument_texts.get(key).cloned().unwrap_or_default();
        let color = argument_value_color(&text, cx);
        let text = if text.is_empty() {
            SharedString::new_static("value")
        } else {
            SharedString::from(text)
        };
        frame.child(code_label(text, color)).into_any_element()
    }

    /// The banner over the tree: the query does not parse, or a change was refused.
    fn render_builder_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.state != ExplorerState::Loaded {
            return None;
        }
        let message = if self.builder.is_unparseable() {
            SharedString::new_static(PARSE_ERROR_BANNER)
        } else {
            self.builder_error.clone()?
        };
        let colors = cx.theme().colors();
        Some(
            h_flex()
                .id(ElementId::Name(SharedString::new_static(
                    BUILDER_BANNER_SELECTOR,
                )))
                .debug_selector(|| BUILDER_BANNER_SELECTOR.to_string())
                .role(Role::Alert)
                .aria_label(message.clone())
                .gap(DynamicSpacing::Base04.rems(cx))
                .px(DynamicSpacing::Base04.rems(cx))
                .py(DynamicSpacing::Base02.rems(cx))
                .rounded_sm()
                .border_1()
                .border_color(colors.border_variant)
                .bg(colors.element_background)
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(IconSize::XSmall)
                        .color(Color::Warning),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(message).size(LabelSize::Small)),
                )
                .into_any_element(),
        )
    }

    /// What a row is read out as; a section says its count and whether it is folded.
    fn row_accessible_label(&self, row: &ExplorerRow) -> SharedString {
        match row {
            ExplorerRow::Section { label, count } => {
                let title = root_title(label);
                let state = if *count == 0 {
                    "empty"
                } else if self.section_open(label, *count) {
                    "expanded"
                } else {
                    "collapsed"
                };
                SharedString::from(format!("{title}, {}, {state}", section_count(*count)))
            }
            row => SharedString::from(row.label()),
        }
    }

    /// A root section's header: chevron, bold title, field count at the right, on the
    /// tinted header fill. An empty section is muted and does not fold.
    #[allow(clippy::too_many_arguments)]
    fn render_section(
        &self,
        base: Stateful<Div>,
        index: usize,
        key: SharedString,
        label: &SharedString,
        count: usize,
        selected: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let colors = cx.theme().colors();
        let expandable = count > 0;
        let open = self.section_open(label, count);
        let text_color = if expandable {
            Color::Default
        } else {
            Color::Muted
        };
        let row = base.bg(colors.element_background);
        let row = if expandable {
            self.row_frame(row, index, key, selected, focused, cx)
                .aria_expanded(open)
        } else {
            row.role(Role::TreeItem)
        };
        row.child(chevron_slot(expandable.then_some(open)))
            .child(
                Label::new(root_title(label))
                    .size(LabelSize::Small)
                    .weight(gpui::FontWeight::BOLD)
                    .color(text_color),
            )
            .child(div().flex_1())
            .child(code_label(
                SharedString::from(section_count(count)),
                Color::Muted,
            ))
    }

    /// The header of the section the top of the list is in, pinned there while its
    /// fields scroll under it; nothing while the list sits at its top.
    fn render_sticky_section(
        &self,
        visible: Range<usize>,
        scroll_top: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let section = (scroll_top < Pixels::ZERO)
            .then(|| {
                self.rows
                    .get(..=visible.start)?
                    .iter()
                    .rposition(|row| matches!(row, ExplorerRow::Section { .. }))
            })
            .flatten()
            // A folded section has nothing under it to pin over; after a fold the list's
            // scroll offset is still stale for a frame, and pinning then would cover the
            // real header.
            .filter(|&index| match self.rows.get(index) {
                Some(ExplorerRow::Section { label, count }) => self.section_open(label, *count),
                _ => false,
            });
        let Some(index) = section else {
            return div().into_any_element();
        };
        let focused = self.focus_handle.is_focused(window);
        div()
            .w_full()
            .pt(-scroll_top)
            .child(
                div()
                    .id(ElementId::Name(SharedString::new_static(
                        "graphql-explorer-sticky-layer",
                    )))
                    // The pinned copy is drawn over the real rows; without occluding,
                    // one click reaches both and toggles the section twice.
                    .occlude()
                    .w_full()
                    .bg(cx.theme().colors().panel_background)
                    .child(self.render_row_as(index, focused, true, window, cx)),
            )
            .into_any_element()
    }

    fn row_frame(
        &self,
        row: Stateful<Div>,
        index: usize,
        key: SharedString,
        selected: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let colors = cx.theme().colors();
        let hovered = !selected && self.hovered.as_ref() == Some(&key);
        row.role(Role::TreeItem)
            .aria_selected(selected)
            // The tree keeps focus: the selected row is announced as the focused item as
            // the arrows move it.
            .when(selected, |row| row.aria_active_descendant())
            .cursor_pointer()
            .border_color(if selected && focused {
                colors.border_focused
            } else {
                colors.border_transparent
            })
            .when(selected, |row| row.bg(colors.element_selected))
            // Hover is tracked rather than styled, so moving the selection with the
            // keys clears it and only the selected row stays filled.
            .when(hovered, |row| row.bg(colors.ghost_element_hover))
            .on_hover(cx.listener(move |this, hovered: &bool, _window, cx| {
                this.set_hovered(&key, *hovered, cx)
            }))
            .on_click(cx.listener(move |this, _event, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.toggle_row(index, cx);
            }))
    }

    /// The Fetching line: the label and its Cancel link.
    fn render_fetching_line(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .debug_selector(|| FETCHING_LINE_SELECTOR.to_string())
            .gap(DynamicSpacing::Base04.rems(cx))
            .child(
                Label::new(SharedString::new_static("Fetching schema…"))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(self.render_cancel_fetch(cx))
    }

    /// The Cancel link while the schema is fetched.
    fn render_cancel_fetch(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_none()
            .debug_selector(|| EXPLORER_CANCEL_SELECTOR.to_string())
            .child(
                Button::new(
                    ElementId::Name(SharedString::new_static(EXPLORER_CANCEL_SELECTOR)),
                    SharedString::new_static("Cancel"),
                )
                .size(ButtonSize::Compact)
                .style(ButtonStyle::Transparent)
                .tooltip(Tooltip::text("Stop fetching the schema"))
                .on_click(
                    cx.listener(|_this, _event, _window, cx| cx.emit(ExplorerEvent::CancelFetch)),
                ),
            )
    }

    /// The panel body when there is no tree to draw: skeleton rows while fetching,
    /// the reason with Retry and "Load from file…" after a failure, Fetch schema
    /// before any.
    fn render_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (title, message, button) = match &self.state {
            ExplorerState::Loaded => return None,
            ExplorerState::Fetching => {
                // With a tree already drawn the tree stays, dimmed; only the line shows.
                // The schema line under the header already says "Fetching schema…".
                let line = self
                    .schema_line
                    .is_none()
                    .then(|| self.render_fetching_line(cx));
                let skeleton_color = cx.theme().colors().element_background;
                let skeleton = self.rows.is_empty().then(|| {
                    (0..SKELETON_ROWS).map(|line| {
                        let depth = usize::from(line != 0);
                        let name_width = SKELETON_NAME_WIDTHS_PX
                            .get(line % SKELETON_NAME_WIDTHS_PX.len())
                            .copied()
                            .unwrap_or(80.);
                        h_flex()
                            .id(("graphql-explorer-skeleton", line))
                            .h(px_to_rems(ROW_HEIGHT_PX))
                            .pl(px_to_rems(row_indent_px(depth) + CHEVRON_SLOT_PX))
                            .pr(DynamicSpacing::Base10.rems(cx))
                            .gap(DynamicSpacing::Base06.rems(cx))
                            .items_center()
                            .child(
                                div()
                                    .h(DynamicSpacing::Base08.rems(cx))
                                    .w(px_to_rems(name_width))
                                    .rounded_sm()
                                    .bg(skeleton_color),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .h(DynamicSpacing::Base08.rems(cx))
                                    .w(px_to_rems(SKELETON_TYPE_WIDTH_PX))
                                    .rounded_sm()
                                    .bg(skeleton_color),
                            )
                    })
                });
                return Some(
                    v_flex()
                        .id("graphql-explorer-fetching")
                        .role(Role::Status)
                        .aria_label(SharedString::new_static("Fetching schema…"))
                        .gap(DynamicSpacing::Base02.rems(cx))
                        .px(DynamicSpacing::Base08.rems(cx))
                        .children(line)
                        .children(skeleton.into_iter().flatten())
                        .into_any_element(),
                );
            }
            ExplorerState::NoSchema => (
                "No schema yet",
                SharedString::new_static("Fetch the schema to browse operations."),
                "Fetch schema",
            ),
            ExplorerState::Failed(message) => {
                ("Couldn’t load the schema", message.clone(), "Retry")
            }
        };
        let failed = matches!(self.state, ExplorerState::Failed(_));
        Some(
            v_flex()
                .id("graphql-explorer-status")
                .role(Role::Status)
                .aria_label(message.clone())
                .items_center()
                .gap(DynamicSpacing::Base04.rems(cx))
                .px(DynamicSpacing::Base12.rems(cx))
                .py(DynamicSpacing::Base08.rems(cx))
                .child(Label::new(SharedString::new_static(title)).weight(gpui::FontWeight::MEDIUM))
                .child(
                    div().w_full().min_w_0().text_center().child(
                        Label::new(message)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
                )
                .child(
                    h_flex()
                        .gap(DynamicSpacing::Base08.rems(cx))
                        .child(
                            h_flex()
                                .debug_selector(|| EXPLORER_FETCH_SELECTOR.to_string())
                                .child(
                                    Button::new(
                                        ElementId::Name(SharedString::new_static(
                                            EXPLORER_FETCH_SELECTOR,
                                        )),
                                        SharedString::new_static(button),
                                    )
                                    .size(ButtonSize::Medium)
                                    .style(ButtonStyle::Outlined)
                                    .start_icon(Icon::new(IconName::RotateCw).size(IconSize::Small))
                                    .tooltip(Tooltip::text("Fetch the schema by introspection"))
                                    .on_click(cx.listener(
                                        |_this, _event, _window, cx| {
                                            cx.emit(ExplorerEvent::FetchSchema)
                                        },
                                    )),
                                ),
                        )
                        .when(failed, |buttons| {
                            buttons.child(
                                h_flex()
                                    .debug_selector(|| EXPLORER_LOAD_FILE_SELECTOR.to_string())
                                    .child(
                                        Button::new(
                                            ElementId::Name(SharedString::new_static(
                                                EXPLORER_LOAD_FILE_SELECTOR,
                                            )),
                                            SharedString::new_static("Load from file…"),
                                        )
                                        .size(ButtonSize::Medium)
                                        .style(ButtonStyle::Subtle)
                                        .start_icon(Icon::new(IconName::File).size(IconSize::Small))
                                        .tooltip(Tooltip::text(
                                            "Load an introspection result saved as JSON",
                                        ))
                                        .on_click(
                                            cx.listener(|_this, _event, _window, cx| {
                                                cx.emit(ExplorerEvent::LoadSchemaFile)
                                            }),
                                        ),
                                    ),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    /// The folded panel: a 32 px rail whose button opens it again.
    fn render_collapsed(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        v_flex()
            .id(ElementId::Name(SharedString::new_static(EXPLORER_SELECTOR)))
            .debug_selector(|| EXPLORER_SELECTOR.to_string())
            .role(Role::Group)
            .aria_label(SharedString::new_static("Schema explorer (hidden)"))
            .flex_none()
            .w(px_to_rems(RAIL_WIDTH_PX))
            .h_full()
            .items_center()
            .py(DynamicSpacing::Base04.rems(cx))
            .bg(colors.panel_background)
            .border_1()
            .border_color(colors.border_variant)
            .rounded_sm()
            .child(
                h_flex()
                    .debug_selector(|| EXPLORER_TOGGLE_SELECTOR.to_string())
                    .child(
                        IconButton::new(
                            ElementId::Name(SharedString::new_static(EXPLORER_TOGGLE_SELECTOR)),
                            IconName::PanelLeft,
                            Tooltip::text("Show the schema explorer"),
                        )
                        .size(ButtonSize::Default)
                        .on_click(
                            cx.listener(|this, _event, _window, cx| this.set_collapsed(false, cx)),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// The panel header: the title and its Refetch, Docs and Collapse buttons.
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fetching = self.state == ExplorerState::Fetching;
        h_flex()
            .h(px_to_rems(HEADER_HEIGHT_PX))
            .flex_none()
            .items_center()
            .pl(DynamicSpacing::Base08.rems(cx))
            .pr(DynamicSpacing::Base04.rems(cx))
            .gap(DynamicSpacing::Base02.rems(cx))
            .child(
                div().flex_1().min_w_0().child(
                    Label::new(SharedString::new_static("Explorer"))
                        .size(LabelSize::Small)
                        .weight(gpui::FontWeight::MEDIUM)
                        .truncate(),
                ),
            )
            .child(
                h_flex()
                    .debug_selector(|| FETCH_SCHEMA_SELECTOR.to_string())
                    .child(
                        IconButton::new(
                            ElementId::Name(SharedString::new_static(FETCH_SCHEMA_SELECTOR)),
                            IconName::RotateCw,
                            Tooltip::text("Refetch the schema"),
                        )
                        .size(ButtonSize::Default)
                        .disabled(fetching)
                        .on_click(cx.listener(
                            |_this, _event, _window, cx| cx.emit(ExplorerEvent::FetchSchema),
                        )),
                    ),
            )
            .child(
                h_flex()
                    .debug_selector(|| EXPLORER_DOCS_SELECTOR.to_string())
                    .child(
                        Button::new(
                            ElementId::Name(SharedString::new_static(EXPLORER_DOCS_SELECTOR)),
                            SharedString::new_static("Docs"),
                        )
                        .start_icon(Icon::new(IconName::Book))
                        .size(ButtonSize::Compact)
                        .tooltip(Tooltip::text(if self.docs_open {
                            "Hide docs"
                        } else {
                            "Show docs"
                        }))
                        .toggle_state(self.docs_open)
                        .on_click(cx.listener(
                            |this, _event, _window, cx| this.set_docs_open(!this.docs_open, cx),
                        )),
                    ),
            )
            .child(
                h_flex()
                    .debug_selector(|| EXPLORER_TOGGLE_SELECTOR.to_string())
                    .child(
                        IconButton::new(
                            ElementId::Name(SharedString::new_static(EXPLORER_TOGGLE_SELECTOR)),
                            IconName::PanelLeft,
                            Tooltip::text("Hide the schema explorer"),
                        )
                        .size(ButtonSize::Default)
                        .on_click(
                            cx.listener(|this, _event, _window, cx| this.set_collapsed(true, cx)),
                        ),
                    ),
            )
    }

    /// The schema line under the header: where it came from and how old it is, the
    /// failure in the error colour, or "Fetching schema…".
    fn render_schema_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = self.schema_line.as_ref()?;
        let dot = |color: Hsla| {
            div()
                .flex_none()
                .size(px_to_rems(STATUS_DOT_PX))
                .rounded_full()
                .bg(color)
                .into_any_element()
        };
        let (marker, color) = match line.tone {
            SchemaLineTone::Ready => (dot(cx.theme().status().success), Color::Muted),
            SchemaLineTone::Idle => (dot(cx.theme().colors().text_placeholder), Color::Muted),
            SchemaLineTone::Failed => (
                Icon::new(IconName::CircleAlert)
                    .size(IconSize::XSmall)
                    .color(Color::Error)
                    .into_any_element(),
                Color::Error,
            ),
        };
        Some(
            h_flex()
                .id(ElementId::Name(SharedString::new_static(
                    SCHEMA_STATUS_SELECTOR,
                )))
                .debug_selector(|| SCHEMA_STATUS_SELECTOR.to_string())
                .role(Role::Status)
                .aria_label(line.text.clone())
                .flex_none()
                .min_w_0()
                .items_center()
                .gap(DynamicSpacing::Base04.rems(cx))
                .px(DynamicSpacing::Base08.rems(cx))
                .tooltip(Tooltip::text(line.text.clone()).builder())
                .child(marker)
                .child(div().flex_1().min_w_0().child({
                    let label = Label::new(line.text.clone())
                        .size(LabelSize::Small)
                        .color(color);
                    // A failure wraps rather than ending mid-word.
                    if line.tone == SchemaLineTone::Failed {
                        label.into_any_element()
                    } else {
                        label.truncate().into_any_element()
                    }
                }))
                .when(matches!(self.state, ExplorerState::Fetching), |row| {
                    row.child(self.render_cancel_fetch(cx))
                })
                .into_any_element(),
        )
    }

    /// The drag handle over the panel's right border; a double click resets the width.
    fn render_resize_handle(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        div()
            .id(ElementId::Name(SharedString::new_static(
                EXPLORER_RESIZE_SELECTOR,
            )))
            .debug_selector(|| EXPLORER_RESIZE_SELECTOR.to_string())
            .absolute()
            .top_0()
            .right_0()
            .h_full()
            .w(DynamicSpacing::Base04.rems(cx))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .hover(|style| style.bg(colors.border_focused))
            .role(Role::Splitter)
            .aria_label(SharedString::new_static(
                "Resize the schema explorer; double-click resets it",
            ))
            .on_drag(ExplorerResizeDrag(cx.entity_id()), |_, _, _, cx| {
                cx.new(|_| gpui::Empty)
            })
            .on_click(|event: &gpui::ClickEvent, _window, cx| {
                if event.click_count() >= 2 {
                    reset_explorer_width(cx);
                }
            })
            .into_any_element()
    }

    fn handle_resize_drag(
        &mut self,
        event: &gpui::DragMoveEvent<ExplorerResizeDrag>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).0 != cx.entity_id() {
            return;
        }
        cx.set_active_drag_cursor_style(gpui::CursorStyle::ResizeLeftRight, window);
        let window_px = f32::from(event.event.position.x - event.bounds.origin.x);
        // Stored in design px: the 16 px rem the layout constants are written for.
        let rem = f32::from(window.rem_size()).max(1.);
        set_explorer_width(window_px / rem * PIXELS_PER_DESIGN_REM, cx);
    }
}

/// What a drag of the Explorer's resize handle carries: the Explorer it resizes.
#[derive(Clone, Copy)]
pub struct ExplorerResizeDrag(gpui::EntityId);

/// Store a new Explorer width (design px), keeping the fold.
pub fn set_explorer_width(width_px: f32, cx: &mut App) {
    let layout = GraphQlExplorerLayout::get(cx);
    GraphQlExplorerLayout::set(GraphQlExplorerLayout { width_px, ..layout }, cx);
}

/// Put the Explorer back at its default width.
pub fn reset_explorer_width(cx: &mut App) {
    set_explorer_width(GRAPHQL_EXPLORER_WIDTH_DEFAULT, cx);
}

/// The left padding of a row at `depth` (Figma: 8 + depth × 16).
pub(crate) fn row_indent_px(depth: usize) -> f32 {
    ROW_LEFT_PX + INDENT_PX * f32::from(u16::try_from(depth).unwrap_or(u16::MAX))
}

/// The 1 px guides down the indent, one per ancestor level, under its chevron.
fn indent_guides(depth: usize, cx: &App) -> impl Iterator<Item = Div> + use<> {
    let color = cx.theme().colors().border_variant;
    (1..=depth).map(move |level| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px_to_rems(row_indent_px(level - 1) + CHEVRON_SLOT_PX / 2.))
            .w(px_to_rems(1.))
            .bg(color)
    })
}

/// The 14 px chevron column, reserved on every row so the checkboxes line up.
fn chevron_slot(expanded: Option<bool>) -> Div {
    div()
        .flex_none()
        .w(px_to_rems(CHEVRON_SLOT_PX))
        .flex()
        .items_center()
        .justify_center()
        .children(expanded.map(|expanded| {
            Icon::new(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(IconSize::XSmall)
            .color(Color::Muted)
        }))
}

/// A section's field count as drawn: "none", "1 field", "287 fields".
fn section_count(count: usize) -> String {
    match count {
        0 => String::from("none"),
        1 => String::from("1 field"),
        count => format!("{count} fields"),
    }
}

/// Pins the header of the section being scrolled over to the top of the tree.
struct StickySection(WeakEntity<GraphQlExplorer>);

impl UniformListDecoration for StickySection {
    fn compute(
        &self,
        visible_range: Range<usize>,
        _bounds: gpui::Bounds<Pixels>,
        scroll_offset: gpui::Point<Pixels>,
        _item_height: Pixels,
        _item_count: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.0
            .update(cx, |explorer, cx| {
                explorer.render_sticky_section(visible_range, scroll_offset.y, window, cx)
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

/// The Docs and section folds of one request's Explorer.
#[derive(Clone)]
struct ExplorerSession {
    docs_open: bool,
    folded_sections: BTreeSet<String>,
}

impl Default for ExplorerSession {
    /// Docs closed; Query open, Mutation and Subscription folded.
    fn default() -> Self {
        Self {
            docs_open: false,
            folded_sections: ["MUTATION", "SUBSCRIPTION"]
                .into_iter()
                .map(String::from)
                .collect(),
        }
    }
}

/// Each request's Explorer Docs and section folds, by request id, for this session.
#[derive(Default)]
struct ExplorerSessions(HashMap<ItemId, ExplorerSession>);

impl gpui::Global for ExplorerSessions {}

/// A root type's title as drawn: the model's "QUERY" reads "Query".
fn root_title(label: &SharedString) -> SharedString {
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => SharedString::from(format!("{first}{}", chars.as_str().to_lowercase())),
        None => label.clone(),
    }
}

/// The row's return type at the right: accent code, cut at a word boundary, the full
/// type in a tooltip.
fn type_label(key: &SharedString, ty: &SharedString) -> impl IntoElement {
    let selector = format!("{EXPLORER_TYPE_PREFIX}{key}");
    div()
        .id(ElementId::Name(SharedString::from(selector.clone())))
        .debug_selector(move || selector.clone())
        // Shrinks before it overflows the panel's right edge; the label ellipsizes.
        .min_w_0()
        .max_w(px_to_rems(TYPE_MAX_PX))
        .overflow_hidden()
        .tooltip(Tooltip::text(ty.clone()).builder())
        .child(code_label(
            SharedString::from(fit_type_name(ty, TYPE_MAX_CHARS)),
            Color::Accent,
        ))
}

/// The 2 px accent bar at the left edge of an argument row's indent.
fn argument_bar(depth: usize, cx: &App) -> Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px_to_rems(
            row_indent_px(depth.saturating_sub(1)) + CHEVRON_SLOT_PX,
        ))
        .w(px_to_rems(ARGUMENT_BAR_PX))
        .bg(cx.theme().colors().accent_background)
}

/// The `$` that marks an argument, in the column the field rows' checkboxes use.
fn argument_glyph(key: &SharedString, cx: &App) -> impl IntoElement {
    let selector = format!("{ARGUMENT_GLYPH_PREFIX}{key}");
    div()
        .debug_selector(move || selector.clone())
        .flex_none()
        .child(code_label(
            SharedString::new_static("$"),
            syntax_key_color(cx),
        ))
}

/// The colour argument names and the `$` glyph share (Figma: `syntax_key`).
fn syntax_key_color(cx: &App) -> Color {
    // The theme's code-key token; `Color` has no variant for it.
    Color::Custom(cx.theme().colors().syntax_key)
}

/// A typed value's colour: a `$variable` in the variable colour, a literal in the
/// string colour, the placeholder when empty.
pub(crate) fn argument_value_color(text: &str, cx: &App) -> Color {
    let colors = cx.theme().colors();
    if text.trim().is_empty() {
        Color::Placeholder
    } else if typed_variable(text).is_some() {
        Color::Custom(colors.variable_resolved)
    } else {
        Color::Custom(colors.syntax_string)
    }
}

/// The legend under the tree: what a `$` row and a checkbox row are.
fn render_legend(cx: &App) -> impl IntoElement {
    let colors = cx.theme().colors();
    let line = |marker: AnyElement, name_color: Color, text: &'static str| {
        h_flex()
            .gap(DynamicSpacing::Base04.rems(cx))
            .items_center()
            .child(marker)
            .child(code_label(SharedString::new_static("name"), name_color))
            .child(
                div().min_w_0().child(
                    Label::new(SharedString::new_static(text))
                        .size(LabelSize::XSmall)
                        .color(Color::Muted)
                        .truncate(),
                ),
            )
    };
    let argument_marker = h_flex()
        .gap(DynamicSpacing::Base02.rems(cx))
        .child(
            div()
                .w(px_to_rems(ARGUMENT_BAR_PX))
                .h(px_to_rems(12.))
                .bg(colors.accent_background),
        )
        .child(code_label(
            SharedString::new_static("$"),
            syntax_key_color(cx),
        ))
        .into_any_element();
    let field_marker = div()
        .size(px_to_rems(10.))
        .rounded_xs()
        .border_1()
        .border_color(colors.border)
        .into_any_element();
    v_flex()
        .id(ElementId::Name(SharedString::new_static(
            EXPLORER_LEGEND_SELECTOR,
        )))
        .debug_selector(|| EXPLORER_LEGEND_SELECTOR.to_string())
        .role(Role::Group)
        .aria_label(SharedString::new_static(
            "Legend: a $ row is an argument, a value you send; a checkbox row is a field, data the server returns",
        ))
        .flex_none()
        .px(DynamicSpacing::Base08.rems(cx))
        .py(DynamicSpacing::Base04.rems(cx))
        .gap(DynamicSpacing::Base02.rems(cx))
        .border_t_1()
        .border_color(colors.border_variant)
        .child(line(argument_marker, syntax_key_color(cx), "Argument: a value you send"))
        .child(line(field_marker, Color::Default, "Field: data the server returns"))
}

fn code_label(text: SharedString, color: Color) -> Label {
    Label::new(text)
        .size(LabelSize::Small)
        .color(color)
        .content_font()
        .truncate()
}

impl Focusable for GraphQlExplorer {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GraphQlExplorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.collapsed {
            return self.render_collapsed(cx);
        }
        let focused = self.focus_handle.is_focused(window);
        let count = self.rows.len();
        let colors = cx.theme().colors();
        let width = GraphQlExplorerLayout::get(cx).width_px;
        let tree = uniform_list(
            "graphql-explorer-rows",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                range
                    .map(|index| this.render_row(index, focused, window, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .with_decoration(StickySection(cx.weak_entity()))
        .track_scroll(&self.scroll)
        .size_full();
        v_flex()
            .id(ElementId::Name(SharedString::new_static(EXPLORER_SELECTOR)))
            .debug_selector(|| EXPLORER_SELECTOR.to_string())
            .role(Role::Group)
            .aria_label(SharedString::new_static("Schema explorer"))
            .relative()
            .flex_none()
            .w(px_to_rems(width))
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .bg(colors.panel_background)
            .border_1()
            .border_color(colors.border_variant)
            .rounded_sm()
            .on_drag_move(cx.listener(Self::handle_resize_drag))
            .child(self.render_header(cx))
            .children(self.render_schema_line(cx))
            .child(
                div()
                    .flex_none()
                    .px(DynamicSpacing::Base08.rems(cx))
                    .pt(DynamicSpacing::Base06.rems(cx))
                    .pb(DynamicSpacing::Base04.rems(cx))
                    .child(
                        field_box(&self.search.focus_handle(cx), window, cx)
                            .id(ElementId::Name(SharedString::new_static(
                                EXPLORER_SEARCH_SELECTOR,
                            )))
                            .debug_selector(|| EXPLORER_SEARCH_SELECTOR.to_string())
                            .key_context(EXPLORER_SEARCH_CONTEXT)
                            .on_action(cx.listener(Self::select_next))
                            .aria_label(SharedString::new_static("Search fields and types"))
                            .when(self.state == ExplorerState::Fetching, |field| {
                                field.opacity(0.5)
                            })
                            .child(div().flex_1().min_w_0().child(self.search.clone())),
                    ),
            )
            .children(self.render_status(cx))
            .children(
                self.render_builder_banner(cx)
                    .map(|banner| div().px(DynamicSpacing::Base08.rems(cx)).child(banner)),
            )
            .when(count > 0, |column| {
                column.child(
                    div()
                        .id(ElementId::Name(SharedString::new_static(
                            "graphql-explorer-tree",
                        )))
                        .key_context(EXPLORER_CONTEXT)
                        .role(Role::Tree)
                        .aria_label(SharedString::new_static("Schema fields"))
                        .track_focus(&self.focus_handle)
                        .on_action(cx.listener(Self::select_next))
                        .on_action(cx.listener(Self::select_previous))
                        .on_action(cx.listener(Self::expand))
                        .on_action(cx.listener(Self::collapse))
                        .on_action(cx.listener(Self::activate))
                        .on_action(cx.listener(Self::focus_search))
                        .on_action(cx.listener(Self::toggle_selected))
                        .flex_1()
                        .min_h_0()
                        .pb(DynamicSpacing::Base04.rems(cx))
                        .when(self.state == ExplorerState::Fetching, |tree| {
                            tree.opacity(0.5)
                        })
                        .child(tree),
                )
            })
            // `Decision:` the legend explains `$` rows against checkbox rows, so it
            // shows while argument rows are listed; a short panel keeps its tree rows.
            .when(
                self.rows
                    .iter()
                    .any(|row| matches!(row, ExplorerRow::Argument { .. })),
                |column| column.child(render_legend(cx)),
            )
            // Last, so the handle paints over the border without taking layout room.
            .child(self.render_resize_handle(cx))
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "graphql_explorer_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_explorer_grid_tests.rs"]
mod grid_tests;

#[cfg(test)]
#[path = "graphql_explorer_search_tests.rs"]
mod search_tests;

#[cfg(test)]
#[path = "graphql_explorer_sections_tests.rs"]
mod sections_tests;

#[cfg(test)]
#[path = "graphql_explorer_sticky_tests.rs"]
mod sticky_tests;

#[cfg(test)]
#[path = "graphql_explorer_arguments_tests.rs"]
mod arguments_tests;

#[cfg(test)]
#[path = "graphql_explorer_value_box_keys_tests.rs"]
mod value_box_keys_tests;

#[cfg(test)]
#[path = "graphql_explorer_search_types_tests.rs"]
mod search_types_tests;
