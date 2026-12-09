//! The GraphQL Docs column (PRD REQ-GQL-03, board 103:1528, Docs column): what the
//! Explorer's selection is. A field shows a breadcrumb (`Query › country › Country`),
//! its name, its signature (`Country.name: String!`), its description, a deprecation
//! notice, a TYPE section listing its return type's fields and an ARGUMENTS section
//! with each argument's type, default and whether it is required. A type shows its
//! kind, description and members.
//!
//! Type names and member names are links (tab-reachable buttons with the `Link` role):
//! following one pushes a page; a breadcrumb crumb goes back to that page.
//!
//! `Decision:` the pages form a stack. Selecting `Query/country/name` in the Explorer
//! builds `[Query, country, Country, name]` — every ancestor is a crumb — so following
//! a link and going back are the same operation as the breadcrumb.
//!
//! `Decision:` the member rows are computed when the page changes and cached in
//! [`GraphQlDocs::rows`]; render draws them through `uniform_list` (a schema type can
//! have hundreds of fields).

use std::sync::Arc;

use gpui::{EventEmitter, FocusHandle, Focusable, Role, UniformListScrollHandle, uniform_list};
use http_engine::graphql_schema::{
    Field, GraphQlSchema, InputValue, SchemaType, TypeKind, TypeRef,
};
use ui::prelude::*;

/// Test hook: the Docs column.
pub const DOCS_SELECTOR: &str = "graphql-docs";
/// Test hook prefix: a type link is `graphql-docs-type-<Type>`.
pub const DOCS_TYPE_LINK_PREFIX: &str = "graphql-docs-type-";
/// Test hook prefix: breadcrumb crumb `n` is `graphql-docs-crumb-<n>`.
pub const DOCS_CRUMB_PREFIX: &str = "graphql-docs-crumb-";

/// Test hook: the signature line.
pub const DOCS_SIGNATURE: &str = "graphql-docs-signature";
/// Test hook: the deprecation banner of a deprecated field.
pub const DOCS_DEPRECATION: &str = "graphql-docs-deprecation";
/// Test hook prefix: member row `n` is `graphql-docs-row-<n>`.
pub const DOCS_ROW_PREFIX: &str = "graphql-docs-row-";
/// Test hook prefix: the deprecation note of row `n`.
pub const DOCS_DEPRECATED_PREFIX: &str = "graphql-docs-deprecated-";

const ROW_HEIGHT_PX: f32 = 24.;

/// One page of the Docs stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocsPage {
    /// A named type.
    Type(String),
    /// A field of an object or interface type.
    Field { owner: String, field: String },
    /// An argument of `owner.field`; `path` is the argument, then the input fields
    /// down to the one shown (`["input", "migrationId"]`).
    Argument {
        owner: String,
        field: String,
        path: Vec<String>,
    },
}

impl DocsPage {
    fn crumb(&self) -> &str {
        match self {
            Self::Type(name) => name,
            Self::Field { field, .. } => field,
            Self::Argument { path, field, .. } => path.last().unwrap_or(field),
        }
    }
}

/// Test hook: the kind badge (ARGUMENT or FIELD).
pub const DOCS_KIND_BADGE: &str = "graphql-docs-kind";
/// Test hook: an argument page's "Use variable" link.
pub const DOCS_USE_VARIABLE: &str = "graphql-docs-use-variable";
/// Test hook: an argument page's SENT AS preview.
pub const DOCS_SENT_AS: &str = "graphql-docs-sent-as";
/// Test hook: a field page's IN RESPONSE AT path.
pub const DOCS_RESPONSE_PATH: &str = "graphql-docs-response-path";

/// What the Docs ask of the Explorer that owns them.
#[derive(Clone, Debug, PartialEq)]
pub enum DocsEvent {
    /// Give the argument row `key` this value (from "Use variable $name").
    SetArgumentValue { key: SharedString, value: String },
}

/// One cached row under the Docs header.
#[derive(Clone, Debug, PartialEq)]
pub enum DocsRow {
    /// A section title: `TYPE Country`, `ARGUMENTS (country)`.
    Heading(SharedString),
    /// A field, argument, input field, enum value or possible type.
    Member {
        name: SharedString,
        /// Where the name links to: a field page of this owner type.
        field_of: Option<String>,
        /// The member's type in GraphQL syntax, and the named type it links to.
        ty: Option<(SharedString, String)>,
        /// `required`, or `= default`.
        detail: Option<SharedString>,
        deprecation: Option<SharedString>,
        /// An argument or input field: drawn in the Explorer's argument style.
        argument: bool,
    },
}

impl DocsRow {
    /// The row's text, as a screen reader and the tests read it.
    pub fn label(&self) -> String {
        match self {
            Self::Heading(title) => title.to_string(),
            Self::Member {
                name,
                ty,
                detail,
                deprecation,
                ..
            } => {
                let mut label = name.to_string();
                if let Some((ty, _)) = ty {
                    label.push_str(&format!(": {ty}"));
                }
                if let Some(detail) = detail {
                    label.push_str(&format!(" {detail}"));
                }
                if let Some(reason) = deprecation {
                    label.push_str(&format!(" (deprecated: {reason})"));
                }
                label
            }
        }
    }
}

fn argument_row(argument: &InputValue) -> DocsRow {
    let required = argument.ty.kind == TypeKind::NonNull && argument.default_value.is_none();
    DocsRow::Member {
        name: argument.name.clone().into(),
        field_of: None,
        ty: type_link(&argument.ty),
        detail: match &argument.default_value {
            Some(default) => Some(format!("= {default}").into()),
            None if required => Some(SharedString::new_static("required")),
            None => None,
        },
        deprecation: None,
        argument: true,
    }
}

fn type_link(ty: &TypeRef) -> Option<(SharedString, String)> {
    ty.named_type()
        .map(|name| (ty.to_string().into(), name.to_string()))
}

fn kind_keyword(kind: TypeKind) -> &'static str {
    match kind {
        TypeKind::Scalar => "scalar",
        TypeKind::Object => "type",
        TypeKind::Interface => "interface",
        TypeKind::Union => "union",
        TypeKind::Enum => "enum",
        TypeKind::InputObject => "input",
        TypeKind::List | TypeKind::NonNull => "",
    }
}

/// The members of `ty`, under a heading starting with `title`. A type with more than
/// one kind of member (an interface's fields and possible types) labels each kind.
fn type_members(ty: &SchemaType, title: &str, rows: &mut Vec<DocsRow>) {
    let name = ty.name.clone().unwrap_or_default();
    rows.push(DocsRow::Heading(
        format!("{title} {name}").trim().to_string().into(),
    ));
    let groups = member_groups(ty);
    let labelled = groups.len() > 1;
    for (group_title, members) in groups {
        if labelled {
            rows.push(DocsRow::Heading(SharedString::new_static(group_title)));
        }
        rows.extend(members);
    }
}

/// `ty`'s members by kind, each kind under its own heading, in schema order; kinds
/// the type has none of are left out.
fn member_groups(ty: &SchemaType) -> Vec<(&'static str, Vec<DocsRow>)> {
    let name = ty.name.clone().unwrap_or_default();
    let fields = ty
        .fields
        .iter()
        .map(|field| DocsRow::Member {
            name: field.name.clone().into(),
            field_of: Some(name.clone()),
            ty: type_link(&field.ty),
            detail: None,
            deprecation: field.deprecation.clone().map(Into::into),
            argument: false,
        })
        .collect();
    let input_fields = ty.input_fields.iter().map(argument_row).collect();
    let values = ty
        .enum_values
        .iter()
        .map(|value| DocsRow::Member {
            name: value.name.clone().into(),
            field_of: None,
            ty: None,
            detail: None,
            deprecation: value.deprecation.clone().map(Into::into),
            argument: false,
        })
        .collect();
    let possible_types = ty
        .possible_types
        .iter()
        .map(|possible| DocsRow::Member {
            name: possible.to_string().into(),
            field_of: None,
            ty: type_link(possible),
            detail: None,
            deprecation: None,
            argument: false,
        })
        .collect();
    [
        ("FIELDS", fields),
        ("INPUT FIELDS", input_fields),
        ("VALUES", values),
        ("POSSIBLE TYPES", possible_types),
    ]
    .into_iter()
    .filter(|(_, members): &(&str, Vec<DocsRow>)| !members.is_empty())
    .collect()
}

/// The Docs column of one GraphQL tab.
pub struct GraphQlDocs {
    schema: Option<Arc<GraphQlSchema>>,
    stack: Vec<DocsPage>,
    rows: Vec<DocsRow>,
    scroll: UniformListScrollHandle,
    /// On the title; a link or crumb moves focus here so the keyboard stays in Docs.
    focus_handle: FocusHandle,
    /// The Explorer row the stack was built from.
    explorer_key: Option<SharedString>,
    /// The value typed for the shown argument, as the Explorer holds it.
    argument_value: String,
}

impl EventEmitter<DocsEvent> for GraphQlDocs {}

impl GraphQlDocs {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            schema: None,
            stack: Vec::new(),
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            explorer_key: None,
            argument_value: String::new(),
        }
    }

    /// Show `value` as the shown argument's value.
    pub fn set_argument_value(&mut self, value: String, cx: &mut Context<Self>) {
        if self.argument_value != value {
            self.argument_value = value;
            cx.notify();
        }
    }

    /// Show pages of `schema`; a different schema clears the stack.
    pub fn set_schema(&mut self, schema: Option<Arc<GraphQlSchema>>, cx: &mut Context<Self>) {
        let same = match (&self.schema, &schema) {
            (Some(shown), Some(next)) => Arc::ptr_eq(shown, next),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.schema = schema;
            self.stack.clear();
            self.rebuild(cx);
        }
    }

    /// Nothing to show: the column hides.
    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    pub fn pages(&self) -> &[DocsPage] {
        &self.stack
    }

    /// Scroll member row `index` into view.
    pub fn reveal_row(&mut self, index: usize, cx: &mut Context<Self>) {
        self.scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Center);
        cx.notify();
    }

    pub fn rows(&self) -> &[DocsRow] {
        &self.rows
    }

    /// The breadcrumb: every page above the current one.
    pub fn crumbs(&self) -> Vec<String> {
        let above = self.stack.len().saturating_sub(1);
        self.stack
            .iter()
            .take(above)
            .map(|page| page.crumb().to_string())
            .collect()
    }

    /// Show the Explorer row whose key is `key` (`Query/country/name`, an argument
    /// `Query/country(code)`, or nothing).
    pub fn show_explorer_key(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        self.stack = key.and_then(|key| self.path_pages(key)).unwrap_or_default();
        self.explorer_key = key.map(|key| SharedString::from(key.to_string()));
        self.rebuild(cx);
    }

    fn path_pages(&self, key: &str) -> Option<Vec<DocsPage>> {
        let schema = self.schema.as_ref()?;
        let (key, argument) = match key.find('(') {
            Some(open) => (key.get(..open)?, key.get(open + 1..)?.strip_suffix(')')),
            None => (key, None),
        };
        let mut segments = key.split('/');
        let root = match segments.next()? {
            "Query" => schema.query_type.clone()?,
            "Mutation" => schema.mutation_type.clone()?,
            "Subscription" => schema.subscription_type.clone()?,
            _ => return None,
        };
        let mut owner = root;
        let mut pages = vec![DocsPage::Type(owner.clone())];
        let mut segments = segments.peekable();
        while let Some(segment) = segments.next() {
            pages.push(DocsPage::Field {
                owner: owner.clone(),
                field: segment.to_string(),
            });
            if segments.peek().is_some() {
                let field = self.field(&owner, segment)?;
                owner = field.ty.named_type()?.to_string();
                pages.push(DocsPage::Type(owner.clone()));
            }
        }
        if let (Some(argument), Some(DocsPage::Field { owner, field })) =
            (argument, pages.last().cloned())
        {
            pages.push(DocsPage::Argument {
                owner,
                field,
                path: argument.split('.').map(str::to_string).collect(),
            });
        }
        Some(pages)
    }

    fn field(&self, owner: &str, name: &str) -> Option<&Field> {
        self.schema
            .as_ref()?
            .type_named(owner)?
            .fields
            .iter()
            .find(|field| field.name == name)
    }

    /// The argument or input field an argument page shows.
    fn input(&self, owner: &str, field: &str, path: &[String]) -> Option<&InputValue> {
        let (first, rest) = path.split_first()?;
        let mut input = self
            .field(owner, field)?
            .args
            .iter()
            .find(|argument| &argument.name == first)?;
        for name in rest {
            input = self
                .schema
                .as_ref()?
                .type_named(input.ty.named_type()?)?
                .input_fields
                .iter()
                .find(|candidate| &candidate.name == name)?;
        }
        Some(input)
    }

    /// What the page is: "ARGUMENT" or "FIELD"; a type page has no badge.
    pub fn kind(&self) -> Option<&'static str> {
        match self.stack.last()? {
            DocsPage::Type(_) => None,
            DocsPage::Field { .. } => Some("FIELD"),
            DocsPage::Argument { .. } => Some("ARGUMENT"),
        }
    }

    /// A field's role in one line: `URI! · field of User · returned in the response`.
    pub fn field_summary(&self) -> Option<String> {
        let DocsPage::Field { owner, field } = self.stack.last()? else {
            return None;
        };
        let field = self.field(owner, field)?;
        Some(format!(
            "{} · field of {owner} · returned in the response",
            field.ty
        ))
    }

    /// Where a field comes back in the response: `data.user.avatarUrl`.
    pub fn response_path(&self) -> Option<String> {
        if !matches!(self.stack.last()?, DocsPage::Field { .. }) {
            return None;
        }
        let fields: Vec<&str> = self
            .stack
            .iter()
            .filter_map(|page| match page {
                DocsPage::Field { field, .. } => Some(field.as_str()),
                _ => None,
            })
            .collect();
        Some(format!("data.{}", fields.join(".")))
    }

    /// The shown argument's name in the query (`login`, or `input` for an input field).
    fn top_argument(&self) -> Option<&str> {
        match self.stack.last()? {
            DocsPage::Argument { path, .. } => path.first().map(String::as_str),
            _ => None,
        }
    }

    /// The value typed for the shown argument.
    pub fn argument_value(&self) -> &str {
        &self.argument_value
    }

    /// How the argument goes out: `user(login: "octocat") { … }`; an empty value
    /// is sent as its `$variable`.
    pub fn sent_as(&self) -> Option<String> {
        let DocsPage::Argument { owner, field, path } = self.stack.last()? else {
            return None;
        };
        let schema = self.schema.as_ref()?;
        let (top, inner) = path.split_first()?;
        let typed = self.argument_value.trim();
        let value = if typed.is_empty() {
            format!("${top}")
        } else if crate::graphql_builder_view::typed_variable(typed).is_some() {
            typed.to_string()
        } else {
            let takes_string = self
                .explorer_key
                .as_deref()
                .and_then(crate::graphql_builder_view::path_of_key)
                .is_none_or(|key_path| {
                    crate::graphql_builder_view::argument_takes_string(schema, &key_path)
                });
            crate::graphql_builder_view::argument_json(typed, takes_string)
        };
        let value = inner
            .iter()
            .rev()
            .fold(value, |value, name| format!("{{ {name}: {value} }}"));
        let field_def = self.field(owner, field)?;
        let selection = field_def
            .ty
            .named_type()
            .and_then(|name| schema.type_named(name))
            .filter(|ty| !ty.fields.is_empty())
            .map_or("", |_| " { … }");
        Some(format!("{field}({top}: {value}){selection}"))
    }

    /// Follow a link to the type `name`.
    pub fn open_type(&mut self, name: &str, cx: &mut Context<Self>) {
        self.push(DocsPage::Type(name.to_string()), cx);
    }

    /// Follow a link to the field `field` of `owner`.
    pub fn open_field(&mut self, owner: &str, field: &str, cx: &mut Context<Self>) {
        self.push(
            DocsPage::Field {
                owner: owner.to_string(),
                field: field.to_string(),
            },
            cx,
        );
    }

    fn push(&mut self, page: DocsPage, cx: &mut Context<Self>) {
        if self.stack.last() != Some(&page) {
            self.stack.push(page);
            self.rebuild(cx);
        }
    }

    /// Go back to crumb `index`, dropping the pages after it.
    pub fn go_to_crumb(&mut self, index: usize, cx: &mut Context<Self>) {
        if index + 1 < self.stack.len() {
            self.stack.truncate(index + 1);
            self.rebuild(cx);
        }
    }

    /// The current page's title.
    pub fn title(&self) -> Option<String> {
        self.stack.last().map(|page| page.crumb().to_string())
    }

    /// The current page's signature: `Query.country(code: ID!): Country`, `type Country`.
    pub fn signature(&self) -> Option<String> {
        match self.stack.last()? {
            DocsPage::Type(name) => {
                let ty = self.schema.as_ref()?.type_named(name)?;
                Some(
                    format!("{} {name}", kind_keyword(ty.kind))
                        .trim()
                        .to_string(),
                )
            }
            DocsPage::Field { owner, field } => {
                let field = self.field(owner, field)?;
                let args = if field.args.is_empty() {
                    String::new()
                } else {
                    let args: Vec<String> = field
                        .args
                        .iter()
                        .map(|argument| match &argument.default_value {
                            Some(default) => {
                                format!("{}: {} = {default}", argument.name, argument.ty)
                            }
                            None => format!("{}: {}", argument.name, argument.ty),
                        })
                        .collect();
                    format!("({})", args.join(", "))
                };
                Some(format!("{owner}.{}{args}: {}", field.name, field.ty))
            }
            DocsPage::Argument { owner, field, path } => {
                let input = self.input(owner, field, path)?;
                let required = input.ty.kind == TypeKind::NonNull && input.default_value.is_none();
                let mut parts = vec![input.ty.to_string()];
                if required {
                    parts.push(String::from("required"));
                } else if let Some(default) = &input.default_value {
                    parts.push(format!("= {default}"));
                }
                let of = if path.len() > 1 {
                    let parent = path.get(..path.len() - 1).unwrap_or_default().join(".");
                    format!("input field of {owner}.{field}({parent})")
                } else {
                    format!("argument of {owner}.{field}")
                };
                parts.push(of);
                parts.push(String::from("sent with the request"));
                Some(parts.join(" · "))
            }
        }
    }

    pub fn description(&self) -> Option<String> {
        match self.stack.last()? {
            DocsPage::Type(name) => self.schema.as_ref()?.type_named(name)?.description.clone(),
            DocsPage::Field { owner, field } => self.field(owner, field)?.description.clone(),
            DocsPage::Argument { owner, field, path } => {
                self.input(owner, field, path)?.description.clone()
            }
        }
    }

    /// The current field's deprecation reason.
    pub fn deprecation(&self) -> Option<String> {
        match self.stack.last()? {
            DocsPage::Type(_) | DocsPage::Argument { .. } => None,
            DocsPage::Field { owner, field } => self.field(owner, field)?.deprecation.clone(),
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        if let Some(schema) = self.schema.clone() {
            match self.stack.last() {
                Some(DocsPage::Type(name)) => {
                    if let Some(ty) = schema.type_named(name) {
                        for (title, members) in member_groups(ty) {
                            rows.push(DocsRow::Heading(SharedString::new_static(title)));
                            rows.extend(members);
                        }
                    }
                }
                Some(DocsPage::Field { owner, field }) => {
                    if let Some(field) = self.field(owner, field) {
                        if let Some(ty) = field
                            .ty
                            .named_type()
                            .and_then(|name| schema.type_named(name))
                        {
                            type_members(ty, "TYPE", &mut rows);
                        }
                        if !field.args.is_empty() {
                            rows.push(DocsRow::Heading(
                                format!("ARGUMENTS ({})", field.name).into(),
                            ));
                            rows.extend(field.args.iter().map(argument_row));
                        }
                    }
                }
                Some(DocsPage::Argument { owner, field, path }) => {
                    let input_type = self
                        .input(owner, field, path)
                        .and_then(|input| input.ty.named_type())
                        .and_then(|name| schema.type_named(name))
                        .filter(|ty| !ty.input_fields.is_empty());
                    if let Some(ty) = input_type {
                        rows.push(DocsRow::Heading(SharedString::new_static("INPUT FIELDS")));
                        rows.extend(ty.input_fields.iter().map(argument_row));
                    }
                }
                None => {}
            }
        }
        self.rows = rows;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    fn type_button(
        &self,
        id: String,
        text: SharedString,
        target: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selector = id.clone();
        h_flex()
            .flex_none()
            .debug_selector(move || selector.clone())
            .child(
                Button::new(ElementId::Name(id.into()), text)
                    .role(Role::Link)
                    .style(ButtonStyle::Transparent)
                    .size(ButtonSize::Compact)
                    .content_font()
                    .label_color(Color::Accent)
                    .tooltip(Tooltip::text(format!("Open the docs of {target}")))
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        this.open_type(&target, cx);
                        window.focus(&this.focus_handle, cx);
                    })),
            )
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index) else {
            return div().into_any_element();
        };
        let owner = self.stack.last().map(DocsPage::crumb).unwrap_or_default();
        let name = match row {
            DocsRow::Heading(title) => title,
            DocsRow::Member { name, .. } => name,
        };
        let selector = format!("{DOCS_ROW_PREFIX}{index}");
        let base = h_flex()
            .id(ElementId::Name(
                format!("graphql-docs-row-{owner}-{name}-{index}").into(),
            ))
            .debug_selector(move || selector.clone())
            .h(px_to_rems(ROW_HEIGHT_PX))
            .w_full()
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base04.rems(cx));
        match row {
            DocsRow::Heading(title) => base
                .role(Role::Heading)
                .aria_label(SharedString::from(row.label()))
                .child(
                    Label::new(title.clone())
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .into_any_element(),
            DocsRow::Member {
                name,
                field_of,
                ty,
                detail,
                deprecation,
                argument,
            } => {
                let argument = *argument;
                let colors = cx.theme().colors();
                let name_element = match field_of {
                    Some(owner) => {
                        let owner = owner.clone();
                        let field = name.to_string();
                        Button::new(
                            ElementId::Name(format!("graphql-docs-field-{owner}.{field}").into()),
                            name.clone(),
                        )
                        .role(Role::Link)
                        .style(ButtonStyle::Transparent)
                        .size(ButtonSize::Compact)
                        .content_font()
                        .tooltip(Tooltip::text(format!("Open the docs of {owner}.{field}")))
                        .on_click(cx.listener(move |this, _event, window, cx| {
                            this.open_field(&owner, &field, cx);
                            window.focus(&this.focus_handle, cx);
                        }))
                        .into_any_element()
                    }
                    None => Label::new(name.clone())
                        .size(LabelSize::Small)
                        .content_font()
                        .when(argument, |label| {
                            label.color(Color::Custom(colors.syntax_key))
                        })
                        .truncate()
                        .into_any_element(),
                };
                // No label of its own: a member row is read from its parts, so its name
                // and type links stay reachable as links rather than hidden under one name.
                base.role(Role::ListItem)
                    .when(argument, |row| {
                        // The Explorer's argument style: tint, accent bar, `$`.
                        row.relative()
                            .pl(DynamicSpacing::Base06.rems(cx))
                            .bg(colors.ghost_element_hover)
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .w(px_to_rems(2.))
                                    .bg(colors.accent_background),
                            )
                            .child(
                                Label::new(SharedString::new_static("$"))
                                    .size(LabelSize::Small)
                                    .content_font()
                                    .color(Color::Custom(colors.syntax_key)),
                            )
                    })
                    .child(
                        div()
                            .flex_none()
                            .when(argument, |name| name.flex_shrink_0().min_w_0())
                            .when(deprecation.is_some(), |name| {
                                name.line_through().opacity(0.6)
                            })
                            .child(name_element),
                    )
                    .when_some(ty.clone(), |row, (text, target)| {
                        row.child(self.type_button(
                            format!("{DOCS_TYPE_LINK_PREFIX}{target}-{index}"),
                            text,
                            target,
                            cx,
                        ))
                    })
                    .when_some(detail.clone(), |row, detail| {
                        row.child(
                            Label::new(detail)
                                .size(LabelSize::XSmall)
                                .color(Color::Warning),
                        )
                    })
                    .when_some(deprecation.clone(), |row, reason| {
                        row.child(
                            div()
                                .id(ElementId::Name(
                                    format!("{DOCS_DEPRECATED_PREFIX}{index}").into(),
                                ))
                                .debug_selector(move || format!("{DOCS_DEPRECATED_PREFIX}{index}"))
                                .min_w_0()
                                .overflow_hidden()
                                .tooltip(Tooltip::text(reason.clone()).builder())
                                .child(
                                    Label::new(format!("deprecated: {reason}"))
                                        .size(LabelSize::XSmall)
                                        .color(Color::Warning)
                                        .truncate(),
                                ),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn render_breadcrumb(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let crumbs = self.crumbs();
        h_flex()
            .id("graphql-docs-breadcrumb")
            .role(Role::Navigation)
            .aria_label(SharedString::new_static("Docs breadcrumb"))
            .flex_wrap()
            .gap(DynamicSpacing::Base02.rems(cx))
            .children(crumbs.into_iter().enumerate().map(|(index, crumb)| {
                let id = format!("{DOCS_CRUMB_PREFIX}{index}");
                let selector = id.clone();
                h_flex()
                    .gap(DynamicSpacing::Base02.rems(cx))
                    .when(index > 0, |crumb| {
                        crumb.child(
                            Label::new(SharedString::new_static("›"))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        )
                    })
                    .child(
                        h_flex().debug_selector(move || selector.clone()).child(
                            Button::new(ElementId::Name(id.into()), crumb.clone())
                                .role(Role::Link)
                                .style(ButtonStyle::Transparent)
                                .size(ButtonSize::Compact)
                                .label_color(Color::Accent)
                                .tooltip(Tooltip::text(format!("Back to {crumb}")))
                                .on_click(cx.listener(move |this, _event, window, cx| {
                                    this.go_to_crumb(index, cx);
                                    window.focus(&this.focus_handle, cx);
                                })),
                        ),
                    )
            }))
    }
}

impl Focusable for GraphQlDocs {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GraphQlDocs {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.title().unwrap_or_default();
        let deprecation = self.deprecation();
        let count = self.rows.len();
        let list = uniform_list(
            "graphql-docs-rows",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                range
                    .map(|index| this.render_row(index, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        v_flex()
            .id(ElementId::Name(SharedString::new_static(DOCS_SELECTOR)))
            .debug_selector(|| DOCS_SELECTOR.to_string())
            .role(Role::Region)
            .aria_label(SharedString::from(format!("Docs: {title}")))
            // Nothing binds Tab window-wide; without this the title and links are dead ends.
            .on_key_down(
                cx.listener(|_this, event: &gpui::KeyDownEvent, window, cx| {
                    let modifiers = event.keystroke.modifiers;
                    if event.keystroke.key != "tab"
                        || modifiers.control
                        || modifiers.alt
                        || modifiers.platform
                        || modifiers.function
                    {
                        return;
                    }
                    if modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .size_full()
            .min_w_0()
            .min_h_0()
            .gap(DynamicSpacing::Base04.rems(cx))
            .child(self.render_breadcrumb(cx))
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .min_w_0()
                    .child(
                        div()
                            .id("graphql-docs-title")
                            .min_w_0()
                            .track_focus(&self.focus_handle)
                            .aria_label(SharedString::from(format!("Docs title: {title}")))
                            .when(deprecation.is_some(), |title| title.line_through())
                            .child(
                                Label::new(title)
                                    .size(LabelSize::Large)
                                    .content_font()
                                    .truncate(),
                            ),
                    )
                    .children(self.kind().map(|kind| render_kind_badge(kind, cx))),
            )
            .children(self.signature().map(|signature| {
                let argument = matches!(self.stack.last(), Some(DocsPage::Argument { .. }));
                div().debug_selector(|| DOCS_SIGNATURE.to_string()).child(
                    Label::new(signature)
                        .size(LabelSize::Small)
                        .when(!argument, |label| label.content_font().color(Color::Accent))
                        .when(argument, |label| label.color(Color::Muted)),
                )
            }))
            .children(self.field_summary().map(|summary| {
                Label::new(summary)
                    .size(LabelSize::Small)
                    .color(Color::Muted)
            }))
            .children(self.description().map(|description| {
                Label::new(description)
                    .size(LabelSize::Small)
                    .color(Color::Muted)
            }))
            .children(deprecation.map(|reason| {
                div()
                    .id(DOCS_DEPRECATION)
                    .debug_selector(|| DOCS_DEPRECATION.to_string())
                    .role(Role::Status)
                    .px(DynamicSpacing::Base04.rems(cx))
                    .py(DynamicSpacing::Base02.rems(cx))
                    .rounded_sm()
                    .bg(cx.theme().status().warning_background)
                    .child(
                        Label::new(format!("Deprecated: {reason}"))
                            .size(LabelSize::Small)
                            .color(Color::Warning),
                    )
            }))
            .children(self.render_argument_sections(cx))
            .children(self.response_path().map(|path| {
                v_flex()
                    .gap(DynamicSpacing::Base02.rems(cx))
                    .child(section_heading("IN RESPONSE AT"))
                    .child(
                        div()
                            .id(DOCS_RESPONSE_PATH)
                            .debug_selector(|| DOCS_RESPONSE_PATH.to_string())
                            .min_w_0()
                            .tooltip(Tooltip::text(path.clone()).builder())
                            .child(
                                Label::new(path)
                                    .size(LabelSize::Small)
                                    .content_font()
                                    .color(Color::Muted)
                                    .truncate(),
                            ),
                    )
            }))
            .child(v_flex().flex_1().min_h_0().child(list))
    }
}

impl GraphQlDocs {
    /// An argument page's VALUE (what was typed, and "Use variable $name") and SENT AS.
    fn render_argument_sections(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let top = self.top_argument()?.to_string();
        let sent_as = self.sent_as()?;
        let colors = cx.theme().colors();
        let value = self.argument_value.clone();
        let value_color = crate::graphql_explorer::argument_value_color(&value, cx);
        let shown = if value.trim().is_empty() {
            SharedString::new_static("value")
        } else {
            SharedString::from(value)
        };
        let key = self.explorer_key.clone();
        let nested = self
            .stack
            .last()
            .is_some_and(|page| matches!(page, DocsPage::Argument { path, .. } if path.len() > 1));
        Some(
            v_flex()
                .gap(DynamicSpacing::Base04.rems(cx))
                .child(section_heading("VALUE"))
                .child(
                    div()
                        .id("graphql-docs-value")
                        .aria_label(SharedString::from(format!("Value of {top}: {shown}")))
                        .px(DynamicSpacing::Base06.rems(cx))
                        .py(DynamicSpacing::Base02.rems(cx))
                        .rounded_sm()
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.editor_background)
                        .min_w_0()
                        .child(
                            Label::new(shown)
                                .size(LabelSize::Small)
                                .content_font()
                                .color(value_color)
                                .truncate(),
                        ),
                )
                .when(!nested, |section| {
                    section.child(
                        h_flex()
                            .debug_selector(|| DOCS_USE_VARIABLE.to_string())
                            .child(
                                Button::new(
                                    ElementId::Name(SharedString::new_static(DOCS_USE_VARIABLE)),
                                    SharedString::from(format!("Use variable ${top}")),
                                )
                                .role(Role::Link)
                                .style(ButtonStyle::Transparent)
                                .size(ButtonSize::Compact)
                                .label_color(Color::Accent)
                                .tooltip(Tooltip::text(format!("Pass {top} the variable ${top}")))
                                .on_click(cx.listener(
                                    move |this, _event, _window, cx| {
                                        if let Some(key) = key.clone() {
                                            let value = format!("${top}");
                                            this.set_argument_value(value.clone(), cx);
                                            cx.emit(DocsEvent::SetArgumentValue { key, value });
                                        }
                                    },
                                )),
                            ),
                    )
                })
                .child(section_heading("SENT AS"))
                .child(
                    div()
                        .id(DOCS_SENT_AS)
                        .debug_selector(|| DOCS_SENT_AS.to_string())
                        .min_w_0()
                        .tooltip(Tooltip::text(sent_as.clone()).builder())
                        .child(
                            // Wraps: the call is the point of the section.
                            Label::new(sent_as).size(LabelSize::Small).content_font(),
                        ),
                ),
        )
    }
}

fn section_heading(text: &'static str) -> Label {
    Label::new(SharedString::new_static(text))
        .size(LabelSize::XSmall)
        .weight(gpui::FontWeight::SEMIBOLD)
        .color(Color::Muted)
}

/// The page's kind as a small pill: ARGUMENT or FIELD.
fn render_kind_badge(kind: &'static str, cx: &App) -> impl IntoElement {
    let status = cx.theme().status();
    div()
        .debug_selector(|| DOCS_KIND_BADGE.to_string())
        .flex_none()
        .px(DynamicSpacing::Base04.rems(cx))
        .rounded_full()
        .border_1()
        .border_color(status.info_border)
        .bg(status.info_background)
        .child(
            Label::new(SharedString::new_static(kind))
                .size(LabelSize::XSmall)
                .weight(gpui::FontWeight::SEMIBOLD)
                .color(Color::Info),
        )
}

#[cfg(test)]
#[path = "graphql_docs_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_docs_member_kinds_tests.rs"]
mod member_kinds_tests;
