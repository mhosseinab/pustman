//! The Message tab's Definition panel (board 103:1715, REQ-GRPC-02): the chosen method's
//! input or output message as a field table — FIELD, TYPE, #, LABEL — with nested
//! messages and enums expandable. Message and enum type names are drawn as links (the
//! info colour) and expand their row when clicked.
//!
//! Keyboard (key context [`DEFINITION_CONTEXT`]): the panel is a tab stop; ↑/↓ move the
//! highlighted row, → expands it, ← collapses it, Enter toggles it.
//!
//! `Decision:` the table is rebuilt from the descriptor only when the shown message
//! descriptor changes (it compares by pool and index, so a reload counts as a change).
//! Every place that changes it calls `refresh_definition`: the method, the side, the
//! toggle, and the descriptor load clearing or setting the pool (`grpc_descriptors.rs`).
//! Nested messages are built one level per expansion and cached by row path.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{
    AnyElement, App, Context, ElementId, Entity, FocusHandle, KeyBinding, ParentElement, Role,
    SharedString, Subscription, UniformListScrollHandle, Window, uniform_list,
};
use grpc_client::message_shape::{
    FieldShape, FieldType, MAX_DEPTH, MessageShape, Stop, field_children, message_shape,
};
use prost_reflect::MessageDescriptor;
use ui::prelude::*;

use super::GrpcEditor;
use crate::graphql_explorer::{Collapse, Expand};

/// The key context the panel answers the keyboard in; [`init`] binds it.
pub const DEFINITION_CONTEXT: &str = "GrpcDefinition";

/// Bind the panel's keys once per app.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(DEFINITION_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(DEFINITION_CONTEXT)),
        KeyBinding::new("right", Expand, Some(DEFINITION_CONTEXT)),
        KeyBinding::new("left", Collapse, Some(DEFINITION_CONTEXT)),
        KeyBinding::new("enter", Activate, Some(DEFINITION_CONTEXT)),
    ]);
}

/// The debug selector of the open Definition panel.
pub const GRPC_DEFINITION_SELECTOR: &str = "grpc-definition";
/// The debug selector of the Message tab's "Definition" toggle.
pub const GRPC_DEFINITION_TOGGLE_SELECTOR: &str = "grpc-definition-toggle";

const ROW_HEIGHT_PX: f32 = 30.;
const PANEL_WIDTH_PX: f32 = 440.;
const NAME_COLUMN_PX: f32 = 150.;
const NUMBER_COLUMN_PX: f32 = 36.;
const INDENT_PX: f32 = 14.;

const INPUT_SIDE_INDEX: usize = 0;
const OUTPUT_SIDE_INDEX: usize = 1;

/// Which message of the method the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefinitionSide {
    Input,
    Output,
}

/// One drawn row of the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefinitionRow {
    /// Field names from the root joined by `.`: stable across expansion.
    pub path: String,
    pub depth: usize,
    pub kind: DefinitionRowKind,
    /// The message the row expands to, and the message names from the root down to the
    /// row's parent: what the recursion guard checks when the row is expanded.
    expands_to: Option<MessageDescriptor>,
    ancestors: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefinitionRowKind {
    Field {
        name: String,
        type_name: String,
        number: u32,
        label: String,
        /// The type is a message or enum: drawn as a link.
        is_link: bool,
        expandable: bool,
        expanded: bool,
        /// Why a message row does not expand, drawn as a hint after the type.
        stop: Option<Stop>,
    },
    /// An expanded enum's values: `enum OrderStatus  PENDING = 0 · PROCESSING = 1`.
    EnumValues(String),
}

pub(super) struct DefinitionPanel {
    open: bool,
    side: DefinitionSide,
    side_bar: Entity<TabBar>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    expanded: BTreeSet<String>,
    selected: usize,
    shape: Option<(MessageDescriptor, MessageShape)>,
    /// Built children of expanded message rows, by row path.
    children: BTreeMap<String, Vec<FieldShape>>,
    rows: Vec<DefinitionRow>,
    _subscription: Subscription,
}

impl DefinitionPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<GrpcEditor>) -> Self {
        let side_bar = cx.new(|cx| {
            TabBar::new(cx).section().with_tabs(vec![
                Tab::new(
                    SharedString::new_static("grpc-definition-input"),
                    SharedString::new_static("Input"),
                ),
                Tab::new(
                    SharedString::new_static("grpc-definition-output"),
                    SharedString::new_static("Output"),
                ),
            ])
        });
        let subscription = cx.subscribe_in(
            &side_bar,
            window,
            |editor: &mut GrpcEditor, _bar, event: &TabBarEvent, _window, cx| {
                let (TabBarEvent::Selected { index } | TabBarEvent::Activated { index }) = event;
                let side = if *index == OUTPUT_SIDE_INDEX {
                    DefinitionSide::Output
                } else {
                    DefinitionSide::Input
                };
                editor.set_definition_side(side, cx);
            },
        );
        DefinitionPanel {
            open: false,
            side: DefinitionSide::Input,
            side_bar,
            focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            expanded: BTreeSet::new(),
            selected: 0,
            shape: None,
            children: BTreeMap::new(),
            rows: Vec::new(),
            _subscription: subscription,
        }
    }
}

fn flatten(
    fields: &[FieldShape],
    parent: &str,
    depth: usize,
    ancestors: &[String],
    tree: (&BTreeSet<String>, &BTreeMap<String, Vec<FieldShape>>),
    rows: &mut Vec<DefinitionRow>,
) {
    let (expanded, children) = tree;
    for field in fields {
        let path = if parent.is_empty() {
            field.name.clone()
        } else {
            format!("{parent}.{}", field.name)
        };
        let enum_line = match &field.field_type {
            FieldType::Enum { full_name, values } => Some(format!(
                "enum {}  {}",
                grpc_client::message_shape::short_type_name(full_name),
                values
                    .iter()
                    .map(|(name, number)| format!("{name} = {number}"))
                    .collect::<Vec<_>>()
                    .join(" · ")
            )),
            _ => None,
        };
        let expandable = field.expands_to.is_some() || enum_line.is_some();
        let is_expanded = expandable && expanded.contains(&path);
        rows.push(DefinitionRow {
            path: path.clone(),
            depth,
            kind: DefinitionRowKind::Field {
                name: field.name.clone(),
                type_name: field.type_name.clone(),
                number: field.number,
                label: field.label.clone(),
                is_link: field.field_type != FieldType::Scalar,
                expandable,
                expanded: is_expanded,
                stop: field.stop,
            },
            expands_to: field.expands_to.clone(),
            ancestors: ancestors.to_vec(),
        });
        if is_expanded {
            if let Some(line) = enum_line {
                rows.push(DefinitionRow {
                    path: format!("{path}#values"),
                    depth: depth + 1,
                    kind: DefinitionRowKind::EnumValues(line),
                    expands_to: None,
                    ancestors: Vec::new(),
                });
            }
            if let (Some(message), Some(fields)) = (&field.expands_to, children.get(&path)) {
                let mut inner = ancestors.to_vec();
                inner.push(message.full_name().to_string());
                flatten(fields, &path, depth + 1, &inner, tree, rows);
            }
        }
    }
}

impl GrpcEditor {
    pub fn is_definition_open(&self) -> bool {
        self.definition.open
    }

    pub fn definition_side(&self) -> DefinitionSide {
        self.definition.side
    }

    /// The panel's drawn rows, as of the last refresh.
    pub fn definition_rows(&self) -> &[DefinitionRow] {
        &self.definition.rows
    }

    /// The fully qualified name of the message the panel shows.
    pub fn definition_message(&self) -> Option<&str> {
        self.definition
            .shape
            .as_ref()
            .map(|(_, shape)| shape.full_name.as_str())
    }

    pub fn toggle_definition(&mut self, cx: &mut Context<Self>) {
        self.definition.open = !self.definition.open;
        self.refresh_definition();
        cx.notify();
    }

    pub fn set_definition_side(&mut self, side: DefinitionSide, cx: &mut Context<Self>) {
        self.definition.side = side;
        let index = match side {
            DefinitionSide::Input => INPUT_SIDE_INDEX,
            DefinitionSide::Output => OUTPUT_SIDE_INDEX,
        };
        if self.definition.side_bar.read(cx).selected() != index {
            self.definition
                .side_bar
                .update(cx, |bar, cx| bar.set_selected(index, cx));
        }
        self.refresh_definition();
        cx.notify();
    }

    /// Expand or collapse the row at `path`.
    pub fn toggle_definition_row(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.definition.expanded.remove(path) {
            self.definition.expanded.insert(path.to_string());
            let row = self.definition.rows.iter().find(|row| row.path == path);
            if let Some(row) = row
                && let Some(message) = &row.expands_to
                && !self.definition.children.contains_key(path)
            {
                let mut ancestors = row.ancestors.clone();
                ancestors.push(message.full_name().to_string());
                let fields = field_children(message, &ancestors);
                self.definition.children.insert(path.to_string(), fields);
            }
        }
        self.rebuild_definition_rows();
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn definition_focus_handle(&self) -> FocusHandle {
        self.definition.focus.clone()
    }

    fn selected_definition_row(&self) -> Option<&DefinitionRow> {
        self.definition.rows.get(self.definition.selected)
    }

    fn select_definition_row(&mut self, selected: usize, cx: &mut Context<Self>) {
        self.definition.selected = selected;
        self.definition
            .scroll
            .scroll_to_item(selected, gpui::ScrollStrategy::Center);
        cx.notify();
    }

    fn definition_select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.definition.rows.len().saturating_sub(1);
        self.select_definition_row((self.definition.selected + 1).min(last), cx);
    }

    fn definition_select_previous(
        &mut self,
        _: &SelectPrevious,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_definition_row(self.definition.selected.saturating_sub(1), cx);
    }

    /// Toggle the selected row when its expanded state is not already `want`.
    fn set_selected_expanded(&mut self, want: Option<bool>, cx: &mut Context<Self>) {
        let Some(row) = self.selected_definition_row() else {
            return;
        };
        let DefinitionRowKind::Field {
            expandable: true,
            expanded,
            ..
        } = row.kind
        else {
            return;
        };
        if want.is_none_or(|want| want != expanded) {
            let path = row.path.clone();
            self.toggle_definition_row(&path, cx);
        }
    }

    fn definition_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        self.set_selected_expanded(Some(true), cx);
    }

    fn definition_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        self.set_selected_expanded(Some(false), cx);
    }

    fn definition_activate(&mut self, _: &Activate, _: &mut Window, cx: &mut Context<Self>) {
        self.set_selected_expanded(None, cx);
    }

    fn shown_descriptor(&self) -> Option<MessageDescriptor> {
        let method = self.chosen_method()?;
        let name = match self.definition.side {
            DefinitionSide::Input => &method.input,
            DefinitionSide::Output => &method.output,
        };
        self.pool.as_ref()?.get_message_by_name(name)
    }

    /// Rebuild the table when the shown message changed (method, side or reload).
    pub(super) fn refresh_definition(&mut self) {
        if !self.definition.open {
            return;
        }
        let descriptor = self.shown_descriptor();
        let current = self.definition.shape.as_ref().map(|(shown, _)| shown);
        if descriptor.as_ref() == current {
            return;
        }
        self.definition.shape = descriptor.map(|descriptor| {
            let shape = message_shape(&descriptor);
            (descriptor, shape)
        });
        self.definition.expanded.clear();
        self.definition.children.clear();
        self.definition.selected = 0;
        self.rebuild_definition_rows();
    }

    fn rebuild_definition_rows(&mut self) {
        let mut rows = Vec::new();
        if let Some((_, shape)) = &self.definition.shape {
            flatten(
                &shape.fields,
                "",
                0,
                std::slice::from_ref(&shape.full_name),
                (&self.definition.expanded, &self.definition.children),
                &mut rows,
            );
        }
        self.definition.selected = self.definition.selected.min(rows.len().saturating_sub(1));
        self.definition.rows = rows;
    }

    /// The "Definition" toggle in the Message tab's header.
    pub(super) fn render_definition_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.definition.open;
        div()
            .debug_selector(|| GRPC_DEFINITION_TOGGLE_SELECTOR.to_string())
            .child(
                Button::new(
                    "grpc-definition-toggle",
                    SharedString::new_static("Definition"),
                )
                .size(ButtonSize::Compact)
                .aria_expanded(open)
                .end_icon(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(IconSize::XSmall),
                )
                .tooltip(Tooltip::text(if open {
                    "Hide the message definitions"
                } else {
                    "Show the input and output message definitions"
                }))
                .on_click(cx.listener(|this, _event, _window, cx| this.toggle_definition(cx))),
            )
            .into_any_element()
    }

    pub(super) fn render_definition_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.definition.open {
            return None;
        }
        let title = self.definition_message().map(|name| {
            h_flex()
                .min_w_0()
                .gap(DynamicSpacing::Base06.rems(cx))
                .font_buffer(cx)
                .text_ui_size(TextSize::Small, cx)
                .child(
                    div()
                        .text_color(Color::Muted.color(cx))
                        .child(SharedString::new_static("message")),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(Color::Info.color(cx))
                        .child(SharedString::from(name.to_string())),
                )
        });
        let body: AnyElement = if self.chosen_method().is_none() {
            empty_note("Pick a method to see its messages.", cx)
        } else if self.definition.rows.is_empty() {
            empty_note("This message has no fields.", cx)
        } else {
            uniform_list(
                "grpc-definition-rows",
                self.definition.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                    range
                        .map(|index| this.render_definition_row(index, window, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.definition.scroll)
            .flex_1()
            .min_h_0()
            .w_full()
            .into_any_element()
        };
        let colors = cx.theme().colors();
        Some(
            v_flex()
                .id("grpc-definition")
                .debug_selector(|| GRPC_DEFINITION_SELECTOR.to_string())
                .role(Role::Tree)
                .aria_label(SharedString::new_static("Message definitions"))
                .track_focus(&self.definition.focus)
                .key_context(DEFINITION_CONTEXT)
                .on_action(cx.listener(Self::definition_select_next))
                .on_action(cx.listener(Self::definition_select_previous))
                .on_action(cx.listener(Self::definition_expand))
                .on_action(cx.listener(Self::definition_collapse))
                .on_action(cx.listener(Self::definition_activate))
                .flex_none()
                .w(px_to_rems(PANEL_WIDTH_PX))
                .h_full()
                .min_h_0()
                .pl(DynamicSpacing::Base08.rems(cx))
                .border_l_1()
                .border_color(colors.border_variant)
                .gap(DynamicSpacing::Base04.rems(cx))
                .child(
                    div()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(self.definition.side_bar.clone()),
                )
                .children(title)
                .child(header_row(cx))
                .child(body)
                .into_any_element(),
        )
    }

    fn render_definition_row(
        &self,
        index: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.definition.rows.get(index) else {
            return div().into_any_element();
        };
        let colors = cx.theme().colors();
        let highlighted =
            self.definition.selected == index && self.definition.focus.is_focused(window);
        let indent = px_to_rems(INDENT_PX * row.depth as f32);
        let id = ElementId::Name(format!("grpc-def-{}", row.path).into());
        match &row.kind {
            DefinitionRowKind::EnumValues(line) => h_flex()
                .id(id)
                .role(Role::TreeItem)
                .aria_label(SharedString::from(line.clone()))
                .h(px_to_rems(ROW_HEIGHT_PX))
                .pl(indent)
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_buffer(cx)
                        .text_ui_size(TextSize::XSmall, cx)
                        .text_color(colors.text_muted)
                        .child(SharedString::from(line.clone())),
                )
                .into_any_element(),
            DefinitionRowKind::Field {
                name,
                type_name,
                number,
                label,
                is_link,
                expandable,
                expanded,
                stop,
            } => {
                let path = row.path.clone();
                let state = match (expandable, expanded) {
                    (true, true) => ", expanded",
                    (true, false) => ", collapsed",
                    _ => "",
                };
                let mut type_cell = h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(DynamicSpacing::Base02.rems(cx))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(if *is_link {
                                Color::Info.color(cx)
                            } else {
                                colors.text
                            })
                            .when(*is_link, |text| text.underline())
                            .child(SharedString::from(type_name.clone())),
                    );
                if *expandable {
                    type_cell = type_cell.child(
                        Icon::new(if *expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                    );
                }
                let hint = stop.map(stop_hint);
                if let Some(hint) = hint {
                    type_cell = type_cell.child(
                        div()
                            .flex_none()
                            .text_color(colors.text_muted)
                            .child(SharedString::new_static(hint)),
                    );
                }
                let expandable_row = *expandable;
                let tooltip = type_tooltip(type_name, *stop);
                h_flex()
                    .id(id)
                    .tooltip(Tooltip::text(tooltip).builder())
                    .role(Role::TreeItem)
                    .when(*expandable, |row| row.aria_expanded(*expanded))
                    .aria_label(SharedString::from(format!(
                        "{name}, {type_name}{}, field {number}{}{state}",
                        hint.map(|hint| format!(" {hint}")).unwrap_or_default(),
                        if label.is_empty() {
                            String::new()
                        } else {
                            format!(", {label}")
                        }
                    )))
                    .h(px_to_rems(ROW_HEIGHT_PX))
                    .w_full()
                    .min_w_0()
                    .font_buffer(cx)
                    .text_ui_size(TextSize::Small, cx)
                    .when(highlighted, |row| row.bg(colors.element_selected))
                    .when(*expandable, |row| {
                        row.cursor_pointer()
                            .hover(|row| row.bg(colors.element_hover))
                    })
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        window.focus(&this.definition.focus, cx);
                        this.select_definition_row(index, cx);
                        if expandable_row {
                            this.toggle_definition_row(&path, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_none()
                            .w(px_to_rems(NAME_COLUMN_PX))
                            .pl(indent)
                            .min_w_0()
                            .truncate()
                            .text_color(colors.text)
                            .child(SharedString::from(name.clone())),
                    )
                    .child(type_cell)
                    .child(
                        div()
                            .flex_none()
                            .w(px_to_rems(NUMBER_COLUMN_PX))
                            .text_color(colors.text)
                            .child(SharedString::from(number.to_string())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px_to_rems(96.))
                            .min_w_0()
                            .truncate()
                            .text_color(colors.text_muted)
                            .child(SharedString::from(label.clone())),
                    )
                    .into_any_element()
            }
        }
    }
}

/// The row's tooltip: the whole type name (the cell truncates it), and why a type
/// whose fields are not offered stops there.
pub(super) fn type_tooltip(type_name: &str, stop: Option<Stop>) -> String {
    match stop {
        None => type_name.to_string(),
        Some(Stop::Recursive) => {
            format!("{type_name} — contains itself, so its fields are not expanded again here")
        }
        Some(Stop::DepthLimit) => format!(
            "{type_name} — nested {MAX_DEPTH} levels deep; the table stops expanding there \
             to stay readable"
        ),
    }
}

/// The hint drawn after a message type whose fields are not offered.
fn stop_hint(stop: Stop) -> &'static str {
    match stop {
        Stop::Recursive => "(recursive)",
        Stop::DepthLimit => "(depth limit)",
    }
}

fn header_row(cx: &mut Context<GrpcEditor>) -> AnyElement {
    let heading = |text: &'static str| {
        Label::new(SharedString::new_static(text))
            .size(LabelSize::XSmall)
            .color(Color::Muted)
    };
    h_flex()
        .w_full()
        .py(DynamicSpacing::Base02.rems(cx))
        .child(
            div()
                .flex_none()
                .w(px_to_rems(NAME_COLUMN_PX))
                .child(heading("FIELD")),
        )
        .child(div().flex_1().child(heading("TYPE")))
        .child(
            div()
                .flex_none()
                .w(px_to_rems(NUMBER_COLUMN_PX))
                .child(heading("#")),
        )
        .child(div().flex_none().w(px_to_rems(96.)).child(heading("LABEL")))
        .into_any_element()
}

fn empty_note(text: &'static str, cx: &mut Context<GrpcEditor>) -> AnyElement {
    div()
        .py(DynamicSpacing::Base08.rems(cx))
        .child(
            Label::new(SharedString::new_static(text))
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}

#[cfg(test)]
#[path = "grpc_definition_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "grpc_definition_tooltip_tests.rs"]
mod tooltip_tests;
