//! The gRPC method picker (board 103:1715): a search field, the methods grouped by
//! service with a kind badge each (stream kinds in the success colour), input → output
//! types (type names in the link colour), and a footer with the keys and counts. ↑/↓ move, Enter picks, Esc closes and
//! hands focus back to the trigger.
//!
//! `Decision:` the popover hangs from the left of the URL row, under the target, and is
//! no wider than [`PICKER_WIDTH_PX`]: right-aligned under the trigger it covered the
//! Message tab's "Use example message" control.

use gpui::{
    AnyElement, Context, ElementId, Entity, Focusable as _, KeyDownEvent, ParentElement, Role,
    SharedString, Subscription, UniformListScrollHandle, Window, anchored, deferred, uniform_list,
};
use grpc_client::descriptors::{MethodInfo, MethodKind};
use text_input::{TextInput, TextInputEvent};
use ui::prelude::*;

use super::{CONTROL_HEIGHT_PX, GRPC_METHOD_PICKER_SELECTOR, GrpcEditor};

const PICKER_ROW_HEIGHT_PX: f32 = 44.;
const PICKER_VISIBLE_ROWS: f32 = 8.;
/// How far PageUp and PageDown move the highlight: a screenful, keeping one row of context.
const PICKER_PAGE_ROWS: isize = 7;
const PICKER_WIDTH_PX: f32 = 460.;

const NO_METHODS: &str = "No methods — load a schema via Server reflection or .proto files.";

/// One row of the method picker: a service heading or a method (index into the
/// editor's methods).
#[derive(Clone, Debug, PartialEq, Eq)]
enum PickerRow {
    Service { name: SharedString, matches: usize },
    Method(usize),
}

/// The open method picker.
pub(super) struct MethodPicker {
    search: Entity<TextInput>,
    rows: Vec<PickerRow>,
    /// The highlighted row; always a method row.
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

/// The method kind as the picker's badge says it.
pub fn kind_label(kind: MethodKind) -> &'static str {
    match kind {
        MethodKind::Unary => "Unary",
        MethodKind::ServerStreaming => "Server stream",
        MethodKind::ClientStreaming => "Client stream",
        MethodKind::Bidi => "Bidi",
    }
}

/// The last segment of a fully qualified name.
pub(super) fn short_name(full_name: &str) -> &str {
    full_name.rsplit('.').next().unwrap_or(full_name)
}

/// The signature as spans: `(text, is_type_name)`. Type names are links (board
/// 103:1715: blue); `stream` and the arrow are plain text.
pub(super) fn signature_parts(method: &MethodInfo) -> Vec<(String, bool)> {
    let (client, server) = match method.kind {
        MethodKind::Unary => (false, false),
        MethodKind::ServerStreaming => (false, true),
        MethodKind::ClientStreaming => (true, false),
        MethodKind::Bidi => (true, true),
    };
    let side = |streamed: bool, name: &str| {
        let stream = streamed.then(|| (String::from("stream "), false));
        stream
            .into_iter()
            .chain([(short_name(name).to_string(), true)])
    };
    side(client, &method.input)
        .chain([(String::from(" → "), false)])
        .chain(side(server, &method.output))
        .collect()
}

/// `Input → Output`, with `stream` before a streamed side.
pub(super) fn signature(method: &MethodInfo) -> String {
    signature_parts(method)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// The picker's rows for `query`: each service with a match, then its matching methods.
fn picker_rows(methods: &[MethodInfo], query: &str) -> Vec<PickerRow> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    let mut current: Option<(String, usize, Vec<usize>)> = None;
    let flush = |group: Option<(String, usize, Vec<usize>)>, rows: &mut Vec<PickerRow>| {
        if let Some((service, matches, indices)) = group
            && matches > 0
        {
            rows.push(PickerRow::Service {
                name: service.into(),
                matches,
            });
            rows.extend(indices.into_iter().map(PickerRow::Method));
        }
    };
    for (index, method) in methods.iter().enumerate() {
        if current
            .as_ref()
            .is_none_or(|(service, _, _)| *service != method.service)
        {
            flush(current.take(), &mut rows);
            current = Some((method.service.clone(), 0, Vec::new()));
        }
        let haystack = format!("{}/{}", method.service, method.method).to_lowercase();
        if (query.is_empty() || haystack.contains(&query))
            && let Some((_, matches, indices)) = current.as_mut()
        {
            *matches += 1;
            indices.push(index);
        }
    }
    flush(current, &mut rows);
    rows
}

/// The first method row of `rows`, the picker's default highlight.
fn first_method_row(rows: &[PickerRow]) -> Option<usize> {
    rows.iter()
        .position(|row| matches!(row, PickerRow::Method(_)))
}

impl GrpcEditor {
    pub fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            return;
        }
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("Search services and methods")
                .without_focus_ring()
        });
        let rows = picker_rows(&self.methods, "");
        let chosen = self
            .methods
            .iter()
            .position(|method| {
                method.service == self.draft.service && method.method == self.draft.method
            })
            .and_then(|chosen| {
                rows.iter()
                    .position(|row| *row == PickerRow::Method(chosen))
            });
        let selected = chosen.or_else(|| first_method_row(&rows));
        let subscription = cx.subscribe_in(&search, window, Self::on_search_event);
        let handle = search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.picker = Some(MethodPicker {
            search,
            rows,
            selected,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: vec![subscription],
        });
        cx.notify();
    }

    /// Re-list the open picker's rows after the methods changed.
    pub(super) fn refresh_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker {
            let query = picker.search.read(cx).text();
            picker.rows = picker_rows(&self.methods, &query);
            picker.selected = first_method_row(&picker.rows);
        }
    }

    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            window.focus(&self.picker_focus, cx);
            cx.notify();
        }
    }

    /// How many methods the picker lists for `query`.
    pub fn picker_rows_for(&self, query: &str) -> usize {
        picker_rows(&self.methods, query)
            .iter()
            .filter(|row| matches!(row, PickerRow::Method(_)))
            .count()
    }

    fn on_search_event(
        &mut self,
        _search: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        match event {
            TextInputEvent::Changed => {
                let query = picker.search.read(cx).text();
                picker.rows = picker_rows(&self.methods, &query);
                picker.selected = first_method_row(&picker.rows);
                cx.notify();
            }
            TextInputEvent::Submitted => self.choose_selected(window, cx),
        }
    }

    fn choose_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index =
            self.picker
                .as_ref()
                .and_then(|picker| match picker.rows.get(picker.selected?) {
                    Some(PickerRow::Method(index)) => Some(*index),
                    _ => None,
                });
        if let Some(index) = index {
            self.choose_method(index, window, cx);
        }
    }

    /// Move the highlight by `delta` method rows, skipping service headings; the first or
    /// last method stops it.
    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let methods: Vec<usize> = picker
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row, PickerRow::Method(_)))
            .map(|(index, _)| index)
            .collect();
        if methods.is_empty() {
            return;
        }
        let current = picker
            .selected
            .and_then(|selected| methods.iter().position(|row| *row == selected));
        let last = methods.len().saturating_sub(1);
        let next = match current {
            None => 0,
            Some(position) if delta < 0 => position.saturating_sub(delta.unsigned_abs()),
            Some(position) => position.saturating_add(delta.unsigned_abs()).min(last),
        };
        if let Some(row) = methods.get(next) {
            picker.selected = Some(*row);
            picker
                .scroll
                .scroll_to_item(*row, gpui::ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn on_picker_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = &event.keystroke.modifiers;
        if modifiers.platform || modifiers.alt || modifiers.shift {
            return;
        }
        // Home and End without Ctrl move the search field's cursor, which binds them
        // first; Ctrl+Home and Ctrl+End (and Home/End off the field) jump the highlight.
        match (modifiers.control, event.keystroke.key.as_str()) {
            (false, "up") => self.move_selection(-1, cx),
            (false, "down") => self.move_selection(1, cx),
            (false, "pageup") => self.move_selection(-PICKER_PAGE_ROWS, cx),
            (false, "pagedown") => self.move_selection(PICKER_PAGE_ROWS, cx),
            (_, "home") => self.move_selection(isize::MIN, cx),
            (_, "end") => self.move_selection(isize::MAX, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn render_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let colors = cx.theme().colors();
        let services = self
            .methods
            .iter()
            .map(|method| method.service.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let row_count = picker.rows.len();
        let list: AnyElement = if row_count == 0 {
            div()
                .p(DynamicSpacing::Base08.rems(cx))
                .child(
                    Label::new(if self.methods.is_empty() {
                        SharedString::new_static(NO_METHODS)
                    } else {
                        SharedString::new_static("No methods match the search.")
                    })
                    .size(LabelSize::Small)
                    .color(Color::Muted),
                )
                .into_any_element()
        } else {
            let visible = PICKER_VISIBLE_ROWS.min(row_count as f32);
            uniform_list(
                "grpc-method-list",
                row_count,
                cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                    range
                        .map(|index| this.render_picker_row(index, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&picker.scroll)
            .h(px_to_rems(PICKER_ROW_HEIGHT_PX * visible))
            .w_full()
            .into_any_element()
        };
        let footer = format!(
            "↑↓ move · Enter select · Esc close · {services} services, {} methods",
            self.methods.len()
        );
        Some(
            div()
                .absolute()
                .top(px_to_rems(CONTROL_HEIGHT_PX + 4.))
                .left_0()
                .child(deferred(
                    anchored().child(
                        v_flex()
                            .id("grpc-method-picker")
                            .debug_selector(|| GRPC_METHOD_PICKER_SELECTOR.to_string())
                            .role(Role::Dialog)
                            .aria_label(SharedString::new_static("Method picker"))
                            .occlude()
                            .w(px_to_rems(PICKER_WIDTH_PX))
                            .elevation_3(cx)
                            .on_key_down(cx.listener(Self::on_picker_key_down))
                            .on_action(cx.listener(Self::handle_cancel))
                            .on_mouse_down_out(
                                cx.listener(|this, _event, window, cx| {
                                    this.close_picker(window, cx)
                                }),
                            )
                            .child(
                                div().p(DynamicSpacing::Base06.rems(cx)).child(
                                    h_flex()
                                        .gap(DynamicSpacing::Base04.rems(cx))
                                        .px(DynamicSpacing::Base06.rems(cx))
                                        .border_1()
                                        .border_color(colors.border)
                                        .rounded_sm()
                                        .bg(colors.editor_background)
                                        .child(
                                            Icon::new(IconName::Search)
                                                .size(IconSize::Small)
                                                .color(Color::Muted),
                                        )
                                        .child(
                                            div().flex_1().min_w_0().child(picker.search.clone()),
                                        ),
                                ),
                            )
                            .child(
                                v_flex()
                                    .id("grpc-method-listbox")
                                    .role(Role::ListBox)
                                    .aria_label(SharedString::new_static("Methods"))
                                    .child(list),
                            )
                            .child(
                                div()
                                    .px(DynamicSpacing::Base08.rems(cx))
                                    .py(DynamicSpacing::Base04.rems(cx))
                                    .border_t_1()
                                    .border_color(colors.border_variant)
                                    .child(
                                        Label::new(SharedString::from(footer))
                                            .size(LabelSize::XSmall)
                                            .color(Color::Muted),
                                    ),
                            ),
                    ),
                ))
                .into_any_element(),
        )
    }

    fn render_picker_row(&self, row_index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = &self.picker else {
            return div().into_any_element();
        };
        let colors = cx.theme().colors();
        match picker.rows.get(row_index) {
            Some(PickerRow::Service { name, matches }) => h_flex()
                .id(ElementId::Name(format!("grpc-service-{name}").into()))
                .h(px_to_rems(PICKER_ROW_HEIGHT_PX))
                .px(DynamicSpacing::Base08.rems(cx))
                .items_end()
                .pb(DynamicSpacing::Base04.rems(cx))
                .gap(DynamicSpacing::Base06.rems(cx))
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .font_buffer(cx)
                        .text_ui_size(TextSize::Small, cx)
                        .text_color(colors.text_muted)
                        .truncate()
                        .child(name.clone()),
                )
                .child(
                    Label::new(SharedString::from(if *matches == 1 {
                        String::from("1 method")
                    } else {
                        format!("{matches} methods")
                    }))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
                )
                .into_any_element(),
            Some(PickerRow::Method(index)) => {
                let Some(method) = self.methods.get(*index) else {
                    return div().into_any_element();
                };
                let index = *index;
                let highlighted = picker.selected == Some(row_index);
                let chosen =
                    method.service == self.draft.service && method.method == self.draft.method;
                let streams = method.kind != MethodKind::Unary;
                let full_name = format!("{}/{}", method.service, method.method);
                h_flex()
                    .id(ElementId::Name(format!("grpc-method-{full_name}").into()))
                    .role(Role::ListBoxOption)
                    .aria_label(SharedString::from(format!(
                        "{} {}, {}",
                        kind_label(method.kind),
                        full_name,
                        signature(method)
                    )))
                    .aria_selected(chosen)
                    // The search field keeps focus: the highlight is announced as the
                    // focused option, as the arrows move it.
                    .when(highlighted, |row| row.aria_active_descendant())
                    .h(px_to_rems(PICKER_ROW_HEIGHT_PX))
                    .w_full()
                    .px(DynamicSpacing::Base08.rems(cx))
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .items_center()
                    .cursor_pointer()
                    .when(highlighted, |row| row.bg(colors.element_selected))
                    .hover(|row| row.bg(colors.element_hover))
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        this.choose_method(index, window, cx)
                    }))
                    .child(h_flex().flex_none().w(px_to_rems(96.)).child({
                        let badge = Badge::new(SharedString::new_static(kind_label(method.kind)));
                        if streams {
                            badge.severity(Severity::Success)
                        } else {
                            badge
                        }
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .font_buffer(cx)
                                    .text_ui_size(TextSize::Small, cx)
                                    .text_color(colors.text)
                                    .truncate()
                                    .child(SharedString::from(method.method.clone())),
                            )
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .font_buffer(cx)
                                    .text_ui_size(TextSize::XSmall, cx)
                                    .children(signature_parts(method).into_iter().map(
                                        |(text, is_type)| {
                                            div()
                                                .flex_none()
                                                .whitespace_nowrap()
                                                .text_color(if is_type {
                                                    Color::Info.color(cx)
                                                } else {
                                                    colors.text_muted
                                                })
                                                .child(SharedString::from(text))
                                        },
                                    )),
                            ),
                    )
                    .children(chosen.then(|| {
                        Icon::new(IconName::Check)
                            .size(IconSize::Small)
                            .color(Color::Accent)
                    }))
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }
}

#[cfg(test)]
#[path = "grpc_method_picker_keys_tests.rs"]
mod keys_tests;
