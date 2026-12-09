//! `{{variable}}` autocomplete behind the request fields (PRD REQ-VAR-04): typing `{{`
//! in a field opens a popover with the variable names of every scope in effect, and
//! choosing one — the arrows and Enter, or a click — inserts it closed with `}}`.
//!
//! The trigger, the replace range and the insert are [`text_input::completion`]'s hook;
//! this module owns what the popover shows: the names across [`ScopeStack`]'s scopes
//! (names only — a value is never read here; the hover that shows one is `variable_hover`), the
//! filtering and the keyboard contract, and the anchored [`VirtualList`] surface under
//! the field.
//!
//! `Decision:` the popover leaves focus in the field — typing keeps narrowing the list —
//! so it is the field's passive overlay rather than an [`ui::ContextMenu`], which is one
//! focusable control whose whole keyboard lives on its own focus handle and whose
//! selection cannot be moved from outside. The surface copies the menu's chrome, and the
//! rows follow `command_palette::picker`'s match-row shape (a child id of the row's
//! stable key, so a click inserts *this* name even if the list re-orders underneath the
//! pointer).
//!
//! `Decision:` the keys are bound in [`VariableAutocomplete::new`] — the
//! `history_panel`'s shape for a crate whose `init` stays untouched — reusing `ui`'s
//! component actions under this module's [`VARIABLE_COMPLETION_CONTEXT`]. Enter arrives
//! as the focused field's [`TextInputEvent::Submitted`] and Escape as
//! `pustman_actions::request::Cancel` (the URL bar's "back out of what is open"
//! contract), so neither needs a binding of its own.
//!
//! The popover itself is generic: a [`CompletionSource`] decides what opens it
//! at the caret, what it lists and what accepting a row writes, and a
//! [`CompletionTarget`] is the field it completes — a single-line [`TextInput`] or a
//! multi-line [`TextArea`]. [`VariableSource`] is the `{{variable}}` source.
//!
//! `Decision:` [`VariableSource`] reads the `{{` trigger through
//! [`text_input::completion::trigger_at`] — the one implementation `TextInput`'s own
//! hook uses — from the target's text and caret, since a [`TextArea`] offers only those.
//! Accepting is one undoable edit on either widget (`TextInput::insert_completion` with
//! a plain [`Completion::replacing`], `TextArea::replace_range`), and an existing `}}`
//! behind the name is replaced along with it so the caret still lands after the braces.
//!
//! `Decision:` only the URL bar carries the popover here (its `url_bar` module
//! attaches [`VariableAutocomplete`] to the field); the Params/Headers cells, the raw
//! body and the Auth fields follow in a later change, each wrapping its input the
//! same way.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    Anchor, AnyElement, App, Context, ElementId, Entity, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window, anchored,
    deferred, point,
};
use pustman_actions::request::Cancel as CancelRequest;
use text_input::completion::Completion;
use text_input::input::Enter;
use text_input::text_area::TextAreaEvent;
use text_input::{TextArea, TextInput, TextInputEvent};
use ui::prelude::*;
use variables::ScopeStack;

/// Test hook: the completion popover's surface.
pub const COMPLETION_POPOVER_SELECTOR: &str = "completion-popover";

/// The key context the popover answers the keyboard in: the arrows move the selection
/// and Tab inserts it. The field's own `"TextInput"` context nests inside this one — the
/// `command_palette::picker` shape.
pub const VARIABLE_COMPLETION_CONTEXT: &str = "VariableCompletion";

/// Marks that this app's keymap already carries [`VARIABLE_COMPLETION_CONTEXT`]'s
/// bindings. [`VariableAutocomplete::new`] is the only door this crate has to bind them
/// (the crate's `init` is outside this module), and a second field must not stack
/// duplicates.
struct CompletionKeysBound;

impl Global for CompletionKeysBound {}

/// One match row's height in pixels at the default scale. Rows are uniform because the
/// virtualized list measures one row for all of them.
const ROW_HEIGHT_PX: f32 = 28.;

/// How many rows the popover shows before it starts scrolling.
const MAX_VISIBLE_ROWS: usize = 8;

/// The width of the popover surface in pixels at the default scale — room for a long
/// variable name; a longer one truncates, with the full name in the row's tooltip.
const POPOVER_WIDTH_PX: f32 = 320.;

/// The closing braces a completed `{{variable}}` placeholder carries.
const CLOSE: &str = "}}";

/// How many frames in a row the popover waits for a text area's caret bounds before it
/// stops asking for another frame; the next edit or paint that has them shows it.
const MAX_CARET_WAITS: u8 = 3;

/// What a source found at the caret: the partial text it filters on and the byte range
/// an accepted row replaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionTrigger {
    pub query: String,
    pub replace_range: Range<usize>,
}

/// What accepting a row writes: `text` over the trigger's range, which first grows by
/// `consumed_after` bytes of the text behind it (the `}}` a placeholder already has).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionInsert {
    pub text: String,
    pub consumed_after: usize,
}

/// Where the popover's rows come from and what choosing one writes.
pub trait CompletionSource: 'static {
    /// The trigger at `caret` in `text`, if the caret sits at one.
    fn trigger(&self, text: &str, caret: usize) -> Option<CompletionTrigger>;
    /// The rows for `query`, in popover order.
    fn items(&self, query: &str) -> Vec<String>;
    /// What accepting `item` writes, given the text behind the trigger's range.
    fn accept_text(&self, item: &str, text_after: &str) -> CompletionInsert;
    /// The list's accessible label.
    fn list_label(&self) -> SharedString;
    /// New variable scopes are in effect. Only a source that lists variables cares.
    fn set_scopes(&mut self, _scopes: Arc<ScopeStack>) {}
}

/// The `{{variable}}` source (REQ-VAR-04): every enabled name in scope, inserted closed
/// with `}}`.
pub struct VariableSource {
    scopes: Arc<ScopeStack>,
}

impl VariableSource {
    pub fn new(scopes: Arc<ScopeStack>) -> Self {
        Self { scopes }
    }
}

impl CompletionSource for VariableSource {
    fn trigger(&self, text: &str, caret: usize) -> Option<CompletionTrigger> {
        let completion = text_input::completion::trigger_at(text, caret)?;
        Some(CompletionTrigger {
            query: completion.query().to_string(),
            replace_range: completion.replace_range().clone(),
        })
    }

    fn items(&self, query: &str) -> Vec<String> {
        names_in_scope(&self.scopes)
            .into_iter()
            .filter(|name| matches_query(name, query))
            .collect()
    }

    fn accept_text(&self, item: &str, text_after: &str) -> CompletionInsert {
        CompletionInsert {
            text: format!("{item}{CLOSE}"),
            consumed_after: if text_after.starts_with(CLOSE) {
                CLOSE.len()
            } else {
                0
            },
        }
    }

    fn list_label(&self) -> SharedString {
        SharedString::new_static("Variable names")
    }

    fn set_scopes(&mut self, scopes: Arc<ScopeStack>) {
        self.scopes = scopes;
    }
}

/// The field a popover completes.
#[derive(Clone)]
pub enum CompletionTarget {
    Input(Entity<TextInput>),
    Area(Entity<TextArea>),
}

impl CompletionTarget {
    fn text(&self, cx: &App) -> String {
        match self {
            Self::Input(input) => input.read(cx).text(),
            Self::Area(area) => area.read(cx).text(),
        }
    }

    fn selected_range(&self, cx: &App) -> Range<usize> {
        match self {
            Self::Input(input) => input.read(cx).selected_range(),
            Self::Area(area) => area.read(cx).selected_range(),
        }
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Input(input) => input.read(cx).focus_handle(cx),
            Self::Area(area) => area.read(cx).focus_handle(cx),
        }
    }

    /// Replace the byte `range` with `text` as one undoable edit (each widget's atomic
    /// path), leaving the caret after the inserted text.
    fn replace(&self, range: Range<usize>, text: &str, window: &mut Window, cx: &mut App) {
        match self {
            Self::Input(input) => input.update(cx, |input, cx| {
                input.insert_completion(&Completion::replacing(range), text, window, cx);
            }),
            Self::Area(area) => area.update(cx, |area, cx| {
                area.replace_range(range, text, window, cx);
            }),
        }
    }

    fn render(&self) -> AnyElement {
        match self {
            Self::Input(input) => input.clone().into_any_element(),
            Self::Area(area) => area.clone().into_any_element(),
        }
    }
}

/// The completion popover behind one field: the trigger its [`CompletionSource`] finds
/// at the field's caret, the rows it matches, and the selection the keyboard and the
/// mouse move.
pub struct VariableAutocomplete {
    /// The field the popover completes — the one it listens to and inserts into.
    target: CompletionTarget,
    /// What the rows are and what accepting one writes.
    source: Box<dyn CompletionSource>,
    /// The trigger at the field's caret, while one is open.
    completion: Option<CompletionTrigger>,
    /// The rows the trigger matches, in the source's order.
    matches: Vec<String>,
    /// The row the selection is on.
    selected: usize,
    /// The list's scroll state, so moving the selection scrolls its row into view.
    scroll_handle: UniformListScrollHandle,
    /// The field's text right after an accept: the edit the accept itself makes must
    /// not reopen the list, even when the inserted name prefixes another.
    accepted_text: Option<String>,
    /// A next-frame repaint is already asked for while the caret's bounds are stale.
    awaiting_caret: bool,
    /// Next-frame repaints asked for in a row without the caret's bounds turning up;
    /// capped so a text area that never reports them cannot repaint every frame.
    caret_waits: u8,
    // Kept so the field's edits keep reaching us; dropping it would silently stop the
    // popover from following the caret.
    _input_subscription: Subscription,
}

impl VariableAutocomplete {
    /// The autocomplete behind `input`, closed. `Decision:` the popover's keys are bound
    /// here (the `history_panel` shape for a crate whose `init` stays untouched):
    /// once per app, so a second field never stacks duplicate bindings.
    pub fn new(input: Entity<TextInput>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_source(
            CompletionTarget::Input(input),
            Box::new(VariableSource::new(Arc::new(ScopeStack::new()))),
            window,
            cx,
        )
    }

    /// A closed popover over `target`, listing `source`'s rows.
    pub fn with_source(
        target: CompletionTarget,
        source: Box<dyn CompletionSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if cx.try_global::<CompletionKeysBound>().is_none() {
            cx.set_global(CompletionKeysBound);
            cx.bind_keys([
                gpui::KeyBinding::new("down", SelectNext, Some(VARIABLE_COMPLETION_CONTEXT)),
                gpui::KeyBinding::new("up", SelectPrevious, Some(VARIABLE_COMPLETION_CONTEXT)),
                gpui::KeyBinding::new("tab", Activate, Some(VARIABLE_COMPLETION_CONTEXT)),
            ]);
        }
        let subscription = match &target {
            CompletionTarget::Input(input) => cx.subscribe_in(input, window, Self::on_input_event),
            CompletionTarget::Area(area) => cx.subscribe_in(area, window, Self::on_area_event),
        };
        Self {
            target,
            source,
            completion: None,
            matches: Vec::new(),
            selected: 0,
            scroll_handle: UniformListScrollHandle::new(),
            accepted_text: None,
            awaiting_caret: false,
            caret_waits: 0,
            _input_subscription: subscription,
        }
    }

    /// Store the scopes the names come from and re-run the trigger against them — the
    /// same `set_scopes` shape as `variable_highlight`.
    pub fn set_scopes(&mut self, scopes: Arc<ScopeStack>, cx: &mut Context<Self>) {
        self.source.set_scopes(scopes);
        self.refresh(cx);
    }

    /// The rows the popover lists right now, in order — what the list draws and a test
    /// reads it by.
    pub fn matches(&self) -> &[String] {
        &self.matches
    }

    /// Whether the popover is showing: the caret sits at a trigger that matches at least
    /// one name (REQ-VAR-04 keeps it closed on an empty result).
    pub fn is_open(&self) -> bool {
        !self.matches.is_empty()
    }

    /// The field's edits drive the popover: every change re-runs the trigger at the
    /// caret, and Enter — which the focused field turns into
    /// [`TextInputEvent::Submitted`] — inserts the selection while the popover is open
    /// (the `command_palette::picker` contract).
    fn on_input_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed => self.refresh(cx),
            TextInputEvent::Submitted => self.accept(window, cx),
        }
    }

    /// A text area's edits re-run the trigger; Enter there breaks the line, so it is
    /// caught before the area sees it while the popover is open ([`Self::capture_enter`]).
    fn on_area_event(
        &mut self,
        _area: &Entity<TextArea>,
        event: &TextAreaEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextAreaEvent::Edited { .. } => self.refresh(cx),
        }
    }

    /// Recompute the trigger and the rows it matches. An empty result keeps the popover
    /// closed; so does a selection, which is not a caret.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let text = self.target.text(cx);
        if self
            .accepted_text
            .take()
            .is_some_and(|accepted| accepted == text)
        {
            self.close(cx);
            return;
        }
        let selection = self.target.selected_range(cx);
        self.completion = if selection.is_empty() {
            self.source.trigger(&self.target.text(cx), selection.start)
        } else {
            None
        };
        self.matches = match &self.completion {
            Some(completion) => self.source.items(&completion.query),
            None => Vec::new(),
        };
        self.selected = 0;
        cx.notify();
    }

    /// Move the selection one row, wrapping around the ends (the
    /// `command_palette::picker` contract, so the arrows never fall off the list).
    fn move_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        self.selected = if forward {
            (self.selected + 1) % count
        } else {
            (self.selected + count - 1) % count
        };
        self.scroll_handle
            .scroll_to_item(self.selected, ScrollStrategy::Top);
        cx.notify();
    }

    /// Insert the selection. Enter, Tab and a click on a row all land here — the one
    /// activation path, so the keyboard and the mouse can never disagree.
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.matches.get(self.selected).cloned() else {
            return;
        };
        self.insert_name(&name, window, cx);
    }

    /// Replace the trigger with what the source writes for `name`, and close the
    /// popover.
    fn insert_name(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(completion) = self.completion.take() else {
            return;
        };
        self.close(cx);
        let text = self.target.text(cx);
        let range = completion.replace_range;
        let text_after = text.get(range.end..).unwrap_or_default();
        let insert = self.source.accept_text(name, text_after);
        let end = range.end + insert.consumed_after.min(text_after.len());
        self.target
            .replace(range.start..end, &insert.text, window, cx);
        self.accepted_text = Some(self.target.text(cx));
    }

    /// Enter accepts the selection in a text area, where it would otherwise break the
    /// line; a single-line field reports Enter as [`TextInputEvent::Submitted`] instead.
    fn capture_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open() || matches!(self.target, CompletionTarget::Input(_)) {
            return;
        }
        // Capture-phase actions keep propagating unless stopped (only the bubble phase
        // stops by default), and the area would then break the line too.
        cx.stop_propagation();
        self.accept(window, cx);
    }

    /// Close the popover and clear the selection with it.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.caret_waits = 0;
        self.completion = None;
        self.matches.clear();
        self.selected = 0;
        cx.notify();
    }

    /// The arrows step the selection while the popover is open. With it closed these
    /// keystrokes are not this field's to consume (the `headers` suggestion contract)
    /// and keep bubbling.
    fn select_next(&mut self, _: &SelectNext, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open() {
            cx.propagate();
            return;
        }
        self.move_selection(true, cx);
    }

    fn select_previous(
        &mut self,
        _: &SelectPrevious,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_open() {
            cx.propagate();
            return;
        }
        self.move_selection(false, cx);
    }

    /// Tab inserts the selection; Enter arrives as the field's
    /// [`TextInputEvent::Submitted`] instead (the `command_palette::picker` shape).
    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open() {
            cx.propagate();
            return;
        }
        self.accept(window, cx);
    }

    /// `request::Cancel` (Escape) closes the popover — the URL bar's "back out of what
    /// is open" contract (`UrlBar::cancel`'s custom-method field does the same). With no
    /// popover open the action keeps bubbling, so it still cancels the send in flight.
    fn cancel(&mut self, _: &CancelRequest, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open() {
            cx.propagate();
            return;
        }
        self.close(cx);
    }

    /// The popover under the field: the anchored floating surface (the `auth_tab` menu
    /// shape) holding the virtualized name list. [`None`] while nothing matches.
    fn render_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.is_open() {
            return None;
        }
        // A text area's caret bounds come from its last paint, which an edit makes
        // stale: draw the popover once they are fresh, the next frame, so it opens
        // under the caret's line rather than somewhere else first.
        let caret = match &self.target {
            CompletionTarget::Area(area) => match area.read(cx).caret_bounds() {
                Some(caret) => {
                    self.caret_waits = 0;
                    Some(caret)
                }
                None => {
                    if !self.awaiting_caret && self.caret_waits < MAX_CARET_WAITS {
                        self.awaiting_caret = true;
                        self.caret_waits += 1;
                        cx.on_next_frame(window, |this, _window, cx| {
                            this.awaiting_caret = false;
                            cx.notify();
                        });
                    }
                    return None;
                }
            },
            CompletionTarget::Input(_) => None,
        };
        // Every element id in this popover derives from the field's focus handle — the
        // control's identity — so two fields can never collide in one frame (the
        // `command_palette::picker` shape).
        let base_id = ElementId::from(&self.target.focus_handle(cx));
        // `VirtualList`'s row-key closure has no `App` to ask us with, so the stable
        // keys are snapshotted here (the picker's shape).
        let row_keys: Vec<ElementId> = self
            .matches
            .iter()
            .map(|name| row_element_id(name))
            .collect();
        let visible_rows = self.matches.len().clamp(1, MAX_VISIBLE_ROWS);
        let list_height = px_to_rems(ROW_HEIGHT_PX * visible_rows as f32);
        let list = VirtualList::new(
            ElementId::NamedChild(Arc::new(base_id.clone()), SharedString::new_static("rows")),
            row_keys.len(),
            move |index| {
                row_keys
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| ElementId::from("completion-row"))
            },
            cx.processor(|this, index: usize, _window, cx| this.render_row(index, cx)),
        )
        .track_scroll(self.scroll_handle.clone());
        let surface = v_flex()
            .id(ElementId::NamedChild(
                Arc::new(base_id),
                SharedString::new_static("completions"),
            ))
            .debug_selector(|| COMPLETION_POPOVER_SELECTOR.to_string())
            .role(Role::ListBox)
            .aria_label(self.source.list_label())
            // A press anywhere outside the popover — the field included — closes it;
            // focus stays wherever that press put it.
            .on_mouse_down_out(cx.listener(|this, _: &gpui::MouseDownEvent, _window, cx| {
                if this.is_open() {
                    this.close(cx);
                }
            }))
            .elevation_2(cx)
            .rounded_sm()
            .py(DynamicSpacing::Base02.rems(cx))
            .w(px_to_rems(POPOVER_WIDTH_PX))
            .max_w_full()
            .child(v_flex().w_full().h(list_height).child(list))
            .child(
                Label::new(SharedString::new_static(
                    "Up/Down choose - Enter accepts - Escape dismisses",
                ))
                .size(LabelSize::XSmall)
                .color(Color::Muted),
            );
        let mut popover = anchored()
            .anchor(Anchor::TopLeft)
            .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx));
        // A text area is many lines tall: the popover opens under the caret's line
        // rather than under the whole area.
        if let Some(caret) = caret {
            popover = popover.position(point(caret.left(), caret.bottom()));
        }
        Some(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .child(deferred(popover.child(surface)).with_priority(1))
                .into_any_element(),
        )
    }

    /// One match row: the variable's name, with the selection's highlight and the click
    /// that inserts it. The clickable container is a child id of the row's stable key
    /// (the `command_palette::picker`'s row shape), so a click inserts *this* name even
    /// if the list re-orders underneath the pointer.
    fn render_row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(name) = self.matches.get(index).cloned() else {
            // The list is told the row count of the same snapshot it draws keys from,
            // so an out-of-range index cannot occur — and must not panic if it ever does.
            return div().into_any_element();
        };
        let selected = index == self.selected;
        // The click inserts *this* name: the closure captures the name, never the row
        // index the list may have shifted by the time it runs.
        let clicked_name = name.clone();
        let row_id = ElementId::NamedChild(
            Arc::new(row_element_id(&name)),
            SharedString::new_static("row"),
        );
        h_flex()
            .id(row_id)
            .role(Role::ListBoxOption)
            .aria_selected(selected)
            .aria_label(name.clone())
            .h(px_to_rems(ROW_HEIGHT_PX))
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base02.rems(cx))
            .px(DynamicSpacing::Base04.rems(cx))
            .rounded_sm()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().colors().ghost_element_hover))
            .when(selected, |row| row.bg(cx.theme().colors().element_selected))
            .tooltip(Tooltip::text(name.clone()).builder())
            .on_click(cx.listener(move |this, _event, window, cx| {
                this.insert_name(&clicked_name, window, cx);
            }))
            .child(Label::new(name).size(LabelSize::Small).truncate())
            .into_any_element()
    }
}

impl Render for VariableAutocomplete {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(VARIABLE_COMPLETION_CONTEXT)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::activate))
            .on_action(cx.listener(Self::cancel))
            .capture_action(cx.listener(Self::capture_enter))
            .relative()
            // A text area fills its frame; without a size here it would lay out 0 high.
            .when(matches!(self.target, CompletionTarget::Area(_)), |this| {
                this.size_full()
            })
            .child(self.target.render())
            .children(self.render_popover(window, cx))
    }
}

/// One row's stable identity: the name it shows — never the row's position, which
/// shifts as the query narrows (the `command_palette::picker`'s match-key shape).
fn row_element_id(name: &str) -> ElementId {
    ElementId::from(format!("completion-{name}"))
}

/// Every enabled variable name the scopes hold, in popover order: narrowest scope
/// first, then by name within a scope, and each name listed once — a name a narrower
/// scope shadows lists at that scope's position only (REQ-VAR-04). Only names are read
/// here: a value never leaves the [`ScopeStack`]. Variables a scope has switched off
/// resolve to nothing (`ScopeStack::find` skips them), so their names are not offered.
fn names_in_scope(scopes: &ScopeStack) -> Vec<String> {
    let mut names = Vec::new();
    let mut listed = BTreeSet::new();
    for scope in scopes.scopes() {
        let mut in_scope: Vec<&str> = scope
            .variables
            .iter()
            .filter(|variable| variable.enabled)
            .map(|variable| variable.key.as_str())
            .collect();
        in_scope.sort_unstable();
        for name in in_scope {
            if listed.insert(name) {
                names.push(name.to_string());
            }
        }
    }
    names
}

/// Whether `name` belongs in the popover for `typed`: the typed partial as a prefix or
/// a substring, case-insensitively (REQ-VAR-04).
fn matches_query(name: &str, typed: &str) -> bool {
    name.to_lowercase().contains(&typed.to_lowercase())
}

#[cfg(test)]
#[path = "variable_autocomplete_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "variable_autocomplete_dismiss_tests.rs"]
mod dismiss_tests;

#[cfg(test)]
#[path = "variable_autocomplete_tab_tests.rs"]
mod tab_tests;
