//! The variables editor as a workspace tab: the [`workspace::Item`] it is to the
//! center pane — title, dirty dot, the close that asks first — and the Postman-style
//! layout it draws: a header with the scope's name, a "Filter variables" field and
//! Save; a full-width table with a sticky header, columns that keep their minimum width
//! and scroll sideways in a narrow window; and an "Add new variable" placeholder row
//! last. Everything that decides *what* a save writes stays in [`super`]; this module
//! only decides how the rows are shown and edited.
//!
//! `Decision:` the table is drawn here rather than with `ui::Table`: that component puts
//! its header inside the rows' own box and gives a column either a fixed width or an
//! equal share, while this screen needs the header outside the vertical scroll (sticky)
//! and flexible columns that stop shrinking at a minimum and scroll sideways instead of
//! truncating their headers. The cells keep the table's tokens (`border_variant`
//! separators, `ghost_element_hover` rows, the compact 32 px row of the design reference's
//! `density.compact-row`).
//!
//! `Decision:` the rows are plain children, not a virtual list — the shape the modal had:
//! a scope holds a handful of variables, every row owns live text fields, and the
//! placeholder row and the scroll-to-added-row behaviour need every row laid out.
//!
//! `Decision:` Escape closes the tab, through the same ask-first close as its close
//! button — the shortcut the dialog had, kept so "Set it…" → Escape still lands back on
//! the request it came from (`return_tab`). Postman has no such key; nothing else binds
//! Escape over this tab, and a dirty tab only ever asks.
//!
//! `Decision:` the close confirmation is an inline bar at the top of the tab (Save,
//! Discard, Cancel), the "Changed on disk" bar's shape in `request_editor`: there is no
//! request-tab close confirmation to reuse (a dirty request tab keeps its draft through
//! the restore instead), and an inline bar keeps the question next to the rows it is
//! about without stacking a dialog over the tab.

use std::collections::BTreeSet;

use api_model::VariableKind;
use gpui::{Action, Entity, Focusable, KeyDownEvent, Stateful, Subscription};
use text_input::{TextInput, TextInputEvent};
use ui::components::context_menu::ContextMenuEvent;
use ui::prelude::*;
use workspace::Item;

use super::{EDITOR_CONTEXT, EnvEditor, NO_VALUE_LABEL, Row, Save, child_id, kind_word};

/// The placeholder row's key field placeholder — Postman's own words.
pub(crate) const ADD_NEW_VARIABLE_LABEL: &str = "Add new variable";

/// The test hook the placeholder row paints under.
pub const PLACEHOLDER_ROW_SELECTOR: &str = "env-editor-placeholder";

/// The test hook the placeholder row's "+" paints under — the "Add variable"
/// button's hook, which it took over.
const ADD_BUTTON_SELECTOR: &str = "env-editor-add";

/// The test hook the close confirmation paints under.
pub const CLOSE_CONFIRM_SELECTOR: &str = "env-editor-close-confirm";

/// What an empty scope says under its placeholder row.
pub(crate) const EMPTY_HELPER_TEXT: &str =
    "No variables yet — type a name in the row above to add one, then Save.";

/// What a filter that hides every row says.
pub(crate) const NO_MATCHES_TEXT: &str = "No variable names match the filter.";

/// The filter field's placeholder: it searches names only, never values.
const FILTER_PLACEHOLDER: &str = "Filter variables";

/// The Type menu's hint beside "Secret": where the value is kept.
pub(crate) const SECRET_MENU_HINT: &str = "keychain";

/// What the close confirmation asks.
const CLOSE_CONFIRM_MESSAGE: &str =
    "These variables have unsaved changes. Save them before closing?";

/// The delete control's accessible label and tooltip, for a row with a key and without.
const DELETE_ROW_PREFIX: &str = "Delete variable ";
const DELETE_UNNAMED_ROW_LABEL: &str = "Delete this variable";

/// Why a secret row's shared cell has no field (REQ-VAR-SHARE-02).
const SECRET_SHARED_TOOLTIP: &str =
    "A secret never has a shared value — the file records its key and description only.";

/// Why a row with neither value field has no local field.
const SECRET_LOCAL_TOOLTIP: &str =
    "A secret's value lives in the OS keychain, never in the local store.";

/// Why a secret row's value cell is a masked field, and where that value lives. A
/// tooltip on a value cell never carries the value itself (module docs).
const SECRET_KEYCHAIN_TOOLTIP: &str =
    "The value is kept in the OS keychain — never in the file or the local store.";

/// The Type dropdown's tooltip.
const TYPE_TOOLTIP: &str = "Variable type — Default, or Secret (kept in the OS keychain)";

/// The design reference's compact row (`density.compact-row`).
const ROW_HEIGHT_PX: f32 = 32.;

/// How far below the Type button its menu drops: to the row's bottom edge — the row's
/// height less the 5 px the 22 px button sits below the row's top.
const TYPE_MENU_OFFSET_PX: f32 = 27.;

/// The filter field's width in the header.
const FILTER_WIDTH_PX: f32 = 240.;

/// The filter box's height: the header's 28 px control row, the Save button's height.
const FILTER_HEIGHT_PX: f32 = 28.;

/// One table column: its header and how it sizes.
struct Column {
    header: &'static str,
    width: ColumnWidth,
}

/// A column is either a fixed control column or a text column that flexes and stops
/// shrinking at its minimum — below that the table scrolls sideways.
#[derive(Clone, Copy)]
enum ColumnWidth {
    Fixed(f32),
    Flex { min: f32 },
}

/// The columns, left to right: enabled | Variable | Type | Shared value | Local
/// value | Description | row actions. The minimums fit every header in full.
const COLUMNS: [Column; 7] = [
    Column {
        header: "",
        width: ColumnWidth::Fixed(32.),
    },
    Column {
        header: "Variable",
        width: ColumnWidth::Flex { min: 140. },
    },
    Column {
        header: "Type",
        width: ColumnWidth::Fixed(104.),
    },
    Column {
        header: "Shared value",
        width: ColumnWidth::Flex { min: 160. },
    },
    Column {
        header: "Local value",
        width: ColumnWidth::Flex { min: 160. },
    },
    Column {
        header: "Description",
        width: ColumnWidth::Flex { min: 140. },
    },
    Column {
        header: "",
        width: ColumnWidth::Fixed(32.),
    },
];

/// The narrowest the table gets before it scrolls sideways: every column's minimum plus
/// the cells' padding.
fn table_min_width(cx: &App) -> Pixels {
    let columns: f32 = COLUMNS
        .iter()
        .map(|column| match column.width {
            ColumnWidth::Fixed(width) | ColumnWidth::Flex { min: width } => width,
        })
        .sum();
    // Each cell pads itself (Base06 a side); the rows add no gaps of their own.
    let padding = DynamicSpacing::Base06.px(cx) * 2. * COLUMNS.len() as f32;
    px(columns) + padding
}

/// Size one cell the way its column says.
fn sized(cell: Div, column: usize, cx: &App) -> Div {
    let Some(column) = COLUMNS.get(column) else {
        return cell;
    };
    let cell = cell.px(DynamicSpacing::Base06.rems(cx));
    match column.width {
        ColumnWidth::Fixed(width) => cell.flex_none().w(px_to_rems(width)),
        ColumnWidth::Flex { min } => cell.flex_1().min_w(px_to_rems(min)),
    }
}

impl EnvEditor {
    /// Whether the editor holds changes no save has written yet — the tab's dirty dot.
    pub fn has_unsaved_changes(&self) -> bool {
        self.dirty
    }

    /// The tab's title: "Globals", the environment's name, or "<Collection> · Variables".
    pub fn title(&self) -> SharedString {
        SharedString::from(self.target.tab_title())
    }

    /// The ids of the rows the filter lets through, in display order.
    pub fn visible_row_ids(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter(|row| !self.filtered_out.contains(&row.id))
            .map(|row| row.id.clone())
            .collect()
    }

    /// The "Filter variables" field.
    pub fn filter_field(&self) -> Entity<TextInput> {
        self.filter_input.clone()
    }

    /// The "Add new variable" placeholder row's key field.
    pub fn placeholder_field(&self) -> Entity<TextInput> {
        self.placeholder_input.clone()
    }

    /// The add control's focus handle — the placeholder row's key field (it took
    /// over from the "Add variable" button): where focus goes when the last row is
    /// deleted.
    pub fn add_button_focus(&self) -> &FocusHandle {
        &self.add_focus
    }

    /// A save started or landed: while one is in flight every field takes
    /// no typing, so nothing is typed into a tab the save is about to close.
    pub(crate) fn set_saving(&mut self, saving: bool, cx: &mut Context<Self>) {
        self.saving = saving;
        let read_only = saving || workspace::read_only::is_read_only(cx);
        for row in &self.rows {
            super::set_row_read_only(row, read_only, cx);
        }
        self.placeholder_input
            .update(cx, |field, cx| field.set_read_only(read_only, cx));
        cx.notify();
    }

    /// Whether a save is in flight.
    pub fn is_saving(&self) -> bool {
        self.saving
    }

    /// Whether the close confirmation is showing.
    pub fn is_confirming_close(&self) -> bool {
        self.confirming_close
    }

    /// Any field changed, a row came or went, or a kind or enabled box turned: work out
    /// again what the dirty dot and the filter show. Computed here, on the change, never
    /// in `render`.
    pub(crate) fn refresh_derived(&mut self, cx: &mut Context<Self>) {
        let dirty =
            !self.deleted.is_empty() || self.rows.iter().any(|row| self.row_is_dirty(row, cx));
        let filter = self.filter_input.read(cx).text().trim().to_lowercase();
        let filtered_out = if filter.is_empty() {
            Default::default()
        } else {
            self.rows
                .iter()
                // Names only, never values: a filter must not become a way to probe what
                // a variable holds.
                .filter(|row| {
                    !row.key_input
                        .read(cx)
                        .text()
                        .to_lowercase()
                        .contains(&filter)
                })
                .map(|row| row.id.clone())
                .collect()
        };
        if dirty != self.dirty || filtered_out != self.filtered_out {
            self.dirty = dirty;
            self.filtered_out = filtered_out;
            cx.notify();
        }
    }

    /// A local value a write outside the editor just stored (`write::write_variable`):
    /// the row's field takes it and so does its baseline, so the tab is not marked dirty
    /// by a value that is already saved. `false` when no plain row opened with `key`.
    pub(crate) fn apply_stored_local_value(
        &mut self,
        key: &str,
        value: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(row) = self.row_by_key(key) else {
            return false;
        };
        let Some(field) = row.local_input.clone() else {
            return false;
        };
        let row_id = row.id.clone();
        // A field the user has edited keeps their text: only one still
        // showing what the tab opened with follows the stored value. Either way the
        // baseline is the stored value now, so an edited field stays dirty.
        let untouched = self
            .baseline
            .get(&row_id)
            .is_some_and(|baseline| baseline.local.as_deref() == Some(&field.read(cx).text()));
        if untouched {
            field.update(cx, |field, cx| field.set_text(value, cx));
        }
        if let Some(baseline) = self.baseline.get_mut(&row_id) {
            baseline.local = Some(value.to_owned());
        }
        self.refresh_derived(cx);
        true
    }

    /// Whether one row differs from what the editor opened with.
    fn row_is_dirty(&self, row: &Row, cx: &App) -> bool {
        let Some(baseline) = self.baseline.get(&row.id) else {
            // An added row is a change by being there.
            return true;
        };
        let text = |field: &Option<Entity<TextInput>>| field.as_ref().map(|f| f.read(cx).text());
        if row.kind != baseline.kind
            || row.enabled != baseline.enabled
            || row.key_input.read(cx).text() != baseline.key
            || row.description_input.read(cx).text() != baseline.description
            || text(&row.shared_input) != baseline.shared
            || text(&row.local_input) != baseline.local
        {
            return true;
        }
        // The masked field against what the open read found — compared in place, so the
        // secret is never copied into a second baseline.
        match &row.secret_input {
            Some(field) => {
                let opened = row
                    .secret_opened_value
                    .as_ref()
                    .map(|value| value.expose())
                    .unwrap_or_default();
                field.read(cx).text() != opened
            }
            None => false,
        }
    }

    /// Watch one field: every change re-derives the dirty dot and the filter.
    pub(crate) fn watch_field(field: &Entity<TextInput>, cx: &mut Context<Self>) {
        // Detached: the subscription goes with the field, which goes with its row.
        cx.subscribe(field, |this, _field, event, cx| {
            if *event == TextInputEvent::Changed {
                this.edits += 1;
                this.refresh_derived(cx);
            }
        })
        .detach();
    }

    /// The placeholder row's key field took text: that text becomes a real added
    /// row — the cursor moves into its key field, after what was typed — and the
    /// placeholder empties again for the next one.
    pub(crate) fn on_placeholder_event(
        &mut self,
        field: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        let typed = field.read(cx).text();
        if typed.is_empty() {
            return;
        }
        field.update(cx, |field, cx| field.set_text("", cx));
        if self.save_blocked {
            return;
        }
        let Some(row_id) = self.add_row(&typed, false, window, cx) else {
            return;
        };
        self.focus_row(&row_id, super::RowFocus::Key, window, cx);
    }

    /// Build the header's filter and the placeholder row's field, and watch both.
    pub(crate) fn build_chrome(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Entity<TextInput>, Vec<Subscription>) {
        let filter = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder(SharedString::new_static(FILTER_PLACEHOLDER))
                .with_text_size(TextSize::Small)
                .in_field_box()
        });
        filter.read(cx).focus_handle(cx).tab_stop(true);
        let placeholder = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder(SharedString::new_static(ADD_NEW_VARIABLE_LABEL))
                .with_text_size(TextSize::Small)
        });
        placeholder.read(cx).focus_handle(cx).tab_stop(true);
        let subscriptions = vec![
            cx.subscribe(&filter, |this, _field, event, cx| {
                if *event == TextInputEvent::Changed {
                    this.refresh_derived(cx);
                }
            }),
            cx.subscribe_in(&placeholder, window, Self::on_placeholder_event),
        ];
        (filter, placeholder, subscriptions)
    }

    /// Open the Type dropdown under one row's Type button.
    fn open_type_menu(&mut self, row_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.type_menu.is_some() {
            return;
        }
        let editor = cx.weak_entity();
        let menu = cx.new(|cx| {
            [VariableKind::Default, VariableKind::Secret]
                .into_iter()
                .fold(ContextMenu::new(cx), |menu, kind| {
                    let editor = editor.clone();
                    let row_id = row_id.to_owned();
                    let menu = menu.entry(kind_word(kind), move |_event, window, cx| {
                        let secret = kind == VariableKind::Secret;
                        if editor
                            .update(cx, |editor, cx| {
                                editor.set_kind(&row_id, secret, window, cx)
                            })
                            .is_err()
                        {
                            // Handled: the editor closed while its menu was open; there
                            // is no row left to change.
                        }
                    });
                    // Where a secret's value lives (board "Variables editor — type
                    // menu, row hover").
                    if kind == VariableKind::Secret {
                        menu.hint(SECRET_MENU_HINT)
                    } else {
                        menu
                    }
                })
        });
        let subscription = cx.subscribe_in(&menu, window, Self::on_type_menu_event);
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.type_menu = Some((row_id.to_owned(), menu, subscription));
        cx.notify();
    }

    /// The Type dropdown is done: it goes, and the keyboard returns to its button.
    fn on_type_menu_event(
        &mut self,
        _menu: &Entity<ContextMenu>,
        event: &ContextMenuEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != ContextMenuEvent::Dismissed {
            return;
        }
        if let Some((row_id, _menu, _subscription)) = self.type_menu.take()
            && let Some(row) = self.rows.iter().find(|row| row.id == row_id)
        {
            window.focus(&row.type_focus, cx);
        }
        cx.notify();
    }

    /// Escape: the tab closes the way the dialog did — back to the tab it was
    /// opened from — and asks first when it holds unsaved changes; with the question up,
    /// Escape is its Cancel. An open Type dropdown takes Escape itself first.
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "escape" || event.keystroke.modifiers.modified() {
            return;
        }
        cx.stop_propagation();
        if self.confirming_close {
            self.cancel_close(window, cx);
        } else if self.dirty {
            self.ask_before_closing(window, cx);
        } else {
            self.close_own_tab(window, cx);
        }
    }

    /// Show the close confirmation (Save, Discard or Cancel) with the keyboard on Save.
    pub(crate) fn ask_before_closing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming_close = true;
        window.focus(&self.close_save_focus, cx);
        cx.notify();
    }

    /// Discard: close the tab without saving.
    pub fn discard_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A save in flight writes whatever Discard says: it is not offered.
        if self.saving {
            return;
        }
        self.confirming_close = false;
        self.close_own_tab(window, cx);
        self.answer_window_close(true, cx);
    }

    /// Cancel the close: the tab stays as it was, and the keyboard returns to it.
    pub fn cancel_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming_close = false;
        self.answer_window_close(false, cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Save from the close confirmation: a save that lands closes the tab (module docs);
    /// one that fails or is refused keeps it open on the message saying why.
    pub fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming_close = false;
        self.save(window, cx);
        cx.notify();
    }

    /// The header band: the scope's name, the filter and Save.
    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .gap(DynamicSpacing::Base08.rems(cx))
            .px(DynamicSpacing::Base12.rems(cx))
            .py(DynamicSpacing::Base06.rems(cx))
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .items_center()
                    .child(Icon::new(IconName::Braces).size(IconSize::Small))
                    .child(
                        div()
                            .id("env-editor-title")
                            .min_w_0()
                            .tooltip(Tooltip::text(self.title()).builder())
                            .child(Label::new(self.title()).size(LabelSize::Large).truncate()),
                    ),
            )
            .child(
                field_box(&self.filter_input.focus_handle(cx), window, cx)
                    .id("env-editor-filter")
                    .flex_none()
                    .w(px_to_rems(FILTER_WIDTH_PX))
                    .h(px_to_rems(FILTER_HEIGHT_PX))
                    .items_center()
                    // The field pads nothing of its own: the gap is the whole space
                    // between the icon and the text.
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .tooltip(Tooltip::text("Filter the rows by variable name").builder())
                    .child(
                        Icon::new(IconName::Filter)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(div().flex_1().min_w_0().child(self.filter_input.clone())),
            )
            .child(
                div().flex_none().child(
                    Button::new(
                        "env-editor-save",
                        if self.saving {
                            SharedString::new_static("Saving…")
                        } else {
                            SharedString::new_static("Save")
                        },
                    )
                    .style(ButtonStyle::Filled)
                    .size(ButtonSize::Medium)
                    .start_icon(Icon::new(IconName::Save))
                    .loading(self.saving)
                    .disabled(self.save_blocked)
                    .tooltip(Tooltip::for_action(
                        "Save the variables",
                        &pustman_actions::workspace::Save,
                    ))
                    .on_click(cx.listener(|_this, _event, window, cx| {
                        window.dispatch_action(Save.boxed_clone(), cx);
                    })),
                ),
            )
    }

    /// The close confirmation (module docs): Save, Discard or Cancel.
    fn render_close_confirm(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let severity = Severity::Warning;
        h_flex()
            .id("env-editor-close-confirm")
            .debug_selector(|| CLOSE_CONFIRM_SELECTOR.to_owned())
            .flex_none()
            .mx(DynamicSpacing::Base12.rems(cx))
            .mt(DynamicSpacing::Base06.rems(cx))
            .items_center()
            .gap(DynamicSpacing::Base06.rems(cx))
            .px(DynamicSpacing::Base06.rems(cx))
            .py(DynamicSpacing::Base06.rems(cx))
            .rounded_md()
            .border_1()
            .bg(severity.background(cx))
            .border_color(severity.border(cx))
            .text_color(severity.color(cx))
            .child(Icon::new(IconName::TriangleAlert).size(IconSize::Small))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(CLOSE_CONFIRM_MESSAGE).size(LabelSize::Small)),
            )
            .child(
                Button::new("env-editor-close-save", "Save")
                    .style(ButtonStyle::Filled)
                    .focus_handle(self.close_save_focus.clone())
                    .on_click(
                        cx.listener(|this, _event, window, cx| this.save_and_close(window, cx)),
                    ),
            )
            .child(
                Button::new("env-editor-close-discard", "Discard")
                    .style(ButtonStyle::Outlined)
                    .disabled(self.saving)
                    .on_click(
                        cx.listener(|this, _event, window, cx| this.discard_and_close(window, cx)),
                    ),
            )
            .child(
                Button::new("env-editor-close-cancel", "Cancel").on_click(
                    cx.listener(|this, _event, window, cx| this.cancel_close(window, cx)),
                ),
            )
    }

    /// The column headers, outside the rows' scroll so they stay put (sticky).
    fn render_column_headers(&self, cx: &App) -> impl IntoElement {
        h_flex()
            .w_full()
            .flex_none()
            .h(px_to_rems(ROW_HEIGHT_PX))
            .bg(cx.theme().colors().panel_background)
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .children(COLUMNS.iter().enumerate().map(|(index, column)| {
                sized(div(), index, cx)
                    .debug_selector(move || format!("env-editor-header-{index}"))
                    .child(
                        Label::new(column.header)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    )
            }))
    }

    /// One row's seven cells.
    fn render_row(
        &self,
        row: &Row,
        duplicate_key: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = ElementId::from(row.id.clone());
        let hover_group = SharedString::from(format!("{}-hover", row.id));
        let locked = self.save_blocked || workspace::read_only::is_read_only(cx);
        let enabled_row_id = row.id.clone();
        let enabled_weak = cx.weak_entity();
        let enabled_cell = Toggle::new(
            child_id(&base, "enabled"),
            "Enabled",
            ToggleState::from(row.enabled),
        )
        .label_hidden()
        .on_change(move |state, _window, cx| {
            if enabled_weak
                .update(cx, |this, cx| {
                    this.set_enabled(&enabled_row_id, state.is_selected(), cx)
                })
                .is_err()
            {
                // Handled: the editor went away with its window; there is no row left to
                // flag.
            }
        });
        let shared_cell = match &row.shared_input {
            Some(field) => field_cell(child_id(&base, "shared"), field, None, cx),
            None => absent_value_cell(child_id(&base, "shared"), SECRET_SHARED_TOOLTIP, cx),
        };
        let local_cell = match &row.local_input {
            Some(field) => field_cell(child_id(&base, "local"), field, None, cx),
            None => match &row.secret_input {
                // A secret row's value cell is the masked keychain field (module docs),
                // behind the lock that says where the value lives.
                Some(field) => h_flex()
                    .w_full()
                    .min_w_0()
                    .child(
                        Icon::new(IconName::Lock)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(div().flex_1().min_w_0().child(field_cell(
                        child_id(&base, "secret"),
                        field,
                        Some(SECRET_KEYCHAIN_TOOLTIP),
                        cx,
                    )))
                    .into_any_element(),
                None => absent_value_cell(child_id(&base, "local"), SECRET_LOCAL_TOOLTIP, cx),
            },
        };
        let menu_open_here = self
            .type_menu
            .as_ref()
            .is_some_and(|(menu_row, _, _)| menu_row == &row.id);
        let type_row_id = row.id.clone();
        let type_cell = div()
            .relative()
            .child(
                Button::new(child_id(&base, "kind"), kind_word(row.kind))
                    .style(ButtonStyle::Outlined)
                    .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::XSmall))
                    .focus_handle(row.type_focus.clone())
                    .aria_expanded(menu_open_here)
                    .disabled(locked)
                    .tooltip(Tooltip::text(TYPE_TOOLTIP).hidden(menu_open_here))
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        this.open_type_menu(&type_row_id, window, cx)
                    })),
            )
            .children(floating_menu(
                &self
                    .type_menu
                    .as_ref()
                    .filter(|(menu_row, _, _)| menu_row == &row.id)
                    .map(|(_, menu, _)| menu.clone()),
                px_to_rems(TYPE_MENU_OFFSET_PX),
                cx,
            ));
        // The delete control names the row it deletes (an accessible label, not an icon
        // alone); it is a button, so Tab reaches it and Enter or Space runs it. It fades
        // in on hover and whenever the keyboard is anywhere in its row.
        let key = row.key_input.read(cx).text();
        let delete_label = if key.trim().is_empty() {
            SharedString::new_static(DELETE_UNNAMED_ROW_LABEL)
        } else {
            SharedString::from(format!("{DELETE_ROW_PREFIX}{}", key.trim()))
        };
        let row_has_focus = row_contains_focus(row, window, cx);
        let delete_row_id = row.id.clone();
        let delete = IconButton::new(
            child_id(&base, "delete"),
            IconName::Trash,
            Tooltip::text(delete_label),
        )
        .focus_handle(row.delete_focus.clone())
        .disabled(locked)
        .on_click(cx.listener(move |this, _event, window, cx| {
            this.delete_row(&delete_row_id, window, cx);
        }));
        let delete = if row_has_focus {
            delete
        } else {
            delete.faded_until_hovered(hover_group.clone())
        };
        let error_outline = duplicate_key.then(|| cx.theme().status().error);
        let cells: [AnyElement; 7] = [
            enabled_cell.into_any_element(),
            field_cell(child_id(&base, "key"), &row.key_input, None, cx),
            type_cell.into_any_element(),
            shared_cell,
            local_cell,
            field_cell(
                child_id(&base, "description"),
                &row.description_input,
                None,
                cx,
            ),
            delete.into_any_element(),
        ];
        row_frame(base, cx)
            .group(hover_group)
            .children(cells.into_iter().enumerate().map(|(index, cell)| {
                body_cell(index, cx)
                    .h_full()
                    // A key two rows share is outlined in both rows (design
                    // fill-in, board "Variables editor — duplicate key error").
                    .when_some(
                        error_outline.filter(|_| index == KEY_COLUMN),
                        |cell, color| cell.border_1().border_color(color),
                    )
                    .child(cell)
            }))
            .into_any_element()
    }

    /// The "Add new variable" row, always last: typing a name in it makes a real row.
    fn render_placeholder_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let locked = self.save_blocked || workspace::read_only::is_read_only(cx);
        // The mouse's one-click way to a new row, and a keyboard stop after the field:
        // an empty row with the cursor in its key (the "Add variable" path).
        let add = div()
            .debug_selector(|| ADD_BUTTON_SELECTOR.to_owned())
            .child(
                IconButton::new(
                    "env-editor-add",
                    IconName::Plus,
                    Tooltip::text("Add a new variable to this scope"),
                )
                .disabled(locked)
                .on_click(cx.listener(|this, _event, window, cx| {
                    // The new row's id only matters to tests; a read-only workspace has
                    // already said why there is none, inline.
                    this.add_variable(window, cx);
                })),
            );
        let cells: [Option<AnyElement>; 7] = [
            None,
            Some(field_cell(
                ElementId::from("env-editor-placeholder-key"),
                &self.placeholder_input,
                None,
                cx,
            )),
            None,
            None,
            None,
            None,
            Some(add.into_any_element()),
        ];
        row_frame(ElementId::from("env-editor-placeholder-row"), cx)
            .debug_selector(|| PLACEHOLDER_ROW_SELECTOR.to_owned())
            .children(
                cells
                    .into_iter()
                    .enumerate()
                    .map(|(index, cell)| body_cell(index, cx).children(cell)),
            )
            .into_any_element()
    }

    /// The table: sticky headers over the scrolled rows, inside a sideways scroll that
    /// only engages below the columns' minimum widths.
    fn render_table(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let duplicates = self.duplicate_keys(cx);
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .filter(|row| !self.filtered_out.contains(&row.id))
            .map(|row| {
                let key = row.key_input.read(cx).text();
                let duplicate = duplicates.contains(key.trim());
                self.render_row(row, duplicate, window, cx)
            })
            .collect();
        // The table hugs its rows and only scrolls once they outgrow the tab.
        div()
            .id("env-editor-hscroll")
            .min_h_0()
            .w_full()
            .overflow_x_scroll()
            .child(
                v_flex()
                    .max_h_full()
                    .w_full()
                    .min_w(table_min_width(cx))
                    .child(self.render_column_headers(cx))
                    .child(
                        v_flex()
                            .id("env-editor-scroll")
                            .track_scroll(&self.scroll_handle)
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(rows)
                            .child(self.render_placeholder_row(cx)),
                    ),
            )
    }

    /// The non-empty keys more than one row carries: a save refuses them.
    pub(crate) fn duplicate_keys(&self, cx: &App) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for row in &self.rows {
            let key = row.key_input.read(cx).text().trim().to_owned();
            if !key.is_empty() && !seen.insert(key.clone()) {
                duplicates.insert(key);
            }
        }
        duplicates
    }

    /// The note under the table: why it holds no rows, if it holds none.
    pub(crate) fn note(&self) -> Option<&'static str> {
        if self.rows.is_empty() {
            Some(EMPTY_HELPER_TEXT)
        } else if self
            .rows
            .iter()
            .all(|row| self.filtered_out.contains(&row.id))
        {
            Some(NO_MATCHES_TEXT)
        } else {
            None
        }
    }
}

impl Render for EnvEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("env-editor")
            .key_context(EDITOR_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_workspace_save))
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .min_w_0()
            .bg(cx.theme().colors().editor_background)
            .text_color(cx.theme().colors().text)
            .child(self.render_header(window, cx))
            .when(self.confirming_close, |this| {
                this.child(self.render_close_confirm(cx))
            })
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .flex_none()
                        .px(DynamicSpacing::Base12.rems(cx))
                        .pt(DynamicSpacing::Base06.rems(cx))
                        .child(Banner::new("env-editor-error", error).severity(Severity::Error)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .p(DynamicSpacing::Base12.rems(cx))
                    .child(
                        v_flex()
                            .min_h_0()
                            .border_1()
                            .border_color(cx.theme().colors().border_variant)
                            .rounded_md()
                            .overflow_hidden()
                            .child(self.render_table(window, cx)),
                    )
                    .children(self.note().map(|note| {
                        div()
                            .flex_none()
                            .child(Label::new(note).size(LabelSize::Small).color(Color::Muted))
                    })),
            )
    }
}

impl Focusable for EnvEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for EnvEditor {
    fn tab_title(&self, _cx: &App) -> SharedString {
        self.title()
    }

    fn is_dirty(&self, _cx: &App) -> bool {
        self.dirty
    }

    // `persistent_id` stays `None`: the tab is session-only and never restored (module
    // docs of [`super`]).

    fn can_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.dirty {
            self.return_after_pane_close(window, cx);
            return true;
        }
        self.ask_before_closing(window, cx);
        false
    }

    /// The window or the app is closing on unsaved variables: the same Save, Discard or
    /// Cancel question a tab close asks, and the window waits on the answer.
    fn ask_before_window_close(
        &mut self,
        answer: workspace::WindowCloseAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_on_window_close(answer, window, cx);
    }
}

/// The Variable (key) column's index in [`COLUMNS`].
const KEY_COLUMN: usize = 1;

/// One body cell of `column`. A text column's field brings its own border and inner
/// padding, so the cell pads only the rest of the way to the header's text edge.
fn body_cell(column: usize, cx: &App) -> Div {
    let cell = sized(div().flex().items_center(), column, cx);
    if matches!(
        COLUMNS.get(column).map(|c| c.width),
        Some(ColumnWidth::Flex { .. })
    ) {
        cell.px(DynamicSpacing::Base01.rems(cx))
    } else {
        cell
    }
}

/// One table row's frame: the compact row height, the column gaps and the separator.
fn row_frame(id: ElementId, cx: &App) -> Stateful<Div> {
    let colors = cx.theme().colors();
    h_flex()
        .id(id)
        .w_full()
        .flex_none()
        .h(px_to_rems(ROW_HEIGHT_PX))
        .items_center()
        .border_b_1()
        .border_color(colors.border_variant)
        .hover(|style| style.bg(colors.ghost_element_hover))
}

/// Whether the keyboard is anywhere in `row`: its delete button then shows at rest.
fn row_contains_focus(row: &Row, window: &Window, cx: &App) -> bool {
    let fields = [
        Some(&row.key_input),
        row.shared_input.as_ref(),
        row.local_input.as_ref(),
        row.secret_input.as_ref(),
        Some(&row.description_input),
    ];
    row.type_focus.is_focused(window)
        || row.delete_focus.is_focused(window)
        || fields
            .into_iter()
            .flatten()
            .any(|field| field.read(cx).focus_handle(cx).is_focused(window))
}

/// A field's cell. The
/// tooltip is a static explanation of the cell, never the field's text — a secret cell's
/// tooltip must outlive its value without leaking it (module docs).
fn field_cell(
    id: ElementId,
    field: &Entity<TextInput>,
    tooltip: Option<&'static str>,
    cx: &App,
) -> AnyElement {
    // Text sits flush in its cell (design board "Environments — panel + variables
    // editor"); the field draws its own focus ring.
    let cell = div()
        .id(id)
        .w_full()
        .min_w_0()
        .px(DynamicSpacing::Base01.rems(cx));
    let cell = match tooltip {
        Some(text) => cell.tooltip(Tooltip::text(text).builder()),
        None => cell,
    };
    cell.child(field.clone()).into_any_element()
}

/// A value cell with no field in it: a secret row's shared cell ("—"). The tooltip says
/// why there is nothing to edit here.
fn absent_value_cell(id: ElementId, tooltip: &'static str, cx: &App) -> AnyElement {
    div()
        .id(id)
        .w_full()
        .min_w_0()
        // The same text edge as a field's: its cell padding plus its inner padding.
        .pl(DynamicSpacing::Base01.rems(cx) + DynamicSpacing::Base04.rems(cx))
        .tooltip(Tooltip::text(tooltip).builder())
        .child(
            Label::new(NO_VALUE_LABEL)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .truncate(),
        )
        .into_any_element()
}
