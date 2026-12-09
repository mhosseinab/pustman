//! Problems in the GraphQL query editor (REQ-GQL-02; Figma 110:8333's problems strip):
//! a moment after the last edit or paste the query is checked off the UI thread —
//! against the schema when one is loaded, for syntax alone after a failed fetch, and
//! not at all while the document is empty or no schema was ever fetched. Each
//! problem's span is underlined in the theme's error colour and its gutter number is
//! red; the strip under the editor folds them to one line ("N problems", the first
//! one, Show all) or lists them in 22 px rows, at most five visible, scrolling inside a
//! fixed height. F8 and shift-F8 step through them; a click on a row jumps to it.
//!
//! Syntax errors come first: while the document does not parse, schema checks are
//! paused and the strip says so. At most [`MAX_PROBLEMS`] are collected; more read
//! "200+ problems".
//!
//! Validation only warns: Send never reads these diagnostics.
//!
//! `Decision:` the check runs on the background executor after a [`VALIDATION_DEBOUNCE`]
//! GPUI timer and the result is cached on the editor; render only reads the cache. A
//! result for text the editor no longer holds is dropped — the edit that changed the text
//! already scheduled the next run.
//!
//! `Decision:` underlines ride on the query area's anchored highlight spans after the
//! `{{variable}}` highlights, told apart by their underline. Each re-highlight of the
//! variables (an edit, a scope or theme change) keeps the anchored underlines, so they
//! follow the text until the next result replaces them.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Focusable, HighlightStyle, KeyBinding, Role, ScrollStrategy, Task, UnderlineStyle,
    UniformListScrollHandle, uniform_list,
};
use http_engine::graphql_assist::{self, Diagnostic};
use http_engine::graphql_schema::GraphQlSchema;
use text_input::Highlight;
use ui::prelude::*;

use crate::graphql_editor::GraphQlEditor;
use crate::graphql_schema_bar::SchemaStatus;

#[cfg(test)]
#[path = "graphql_diagnostics_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_problems_strip_tests.rs"]
mod strip_tests;

#[cfg(test)]
#[path = "graphql_problems_strip_height_tests.rs"]
mod strip_height_tests;

gpui::actions!(
    graphql_problems,
    [
        /// Moves the caret to the next problem in the query.
        NextProblem,
        /// Moves the caret to the previous problem in the query.
        PreviousProblem,
    ]
);

/// Bind F8 and shift-F8 in the request editor. Bound in code, like the Explorer's
/// keys: they are the strip's own gestures, not palette commands.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f8", NextProblem, Some(crate::REQUEST_EDITOR_CONTEXT)),
        KeyBinding::new(
            "shift-f8",
            PreviousProblem,
            Some(crate::REQUEST_EDITOR_CONTEXT),
        ),
    ]);
}

/// How long the query must sit unedited before it is validated.
pub const VALIDATION_DEBOUNCE: Duration = Duration::from_millis(300);
/// The most problems collected; more read "200+ problems".
pub const MAX_PROBLEMS: usize = 200;
/// The most rows the expanded strip shows before it scrolls.
pub const MAX_VISIBLE_ROWS: usize = 5;
/// Test hook: the problems strip under the Query editor.
pub const QUERY_DIAGNOSTICS_SELECTOR: &str = "graphql-query-diagnostics";
/// Test hook: the expanded strip's scrolling list.
pub const PROBLEMS_LIST_SELECTOR: &str = "graphql-problems-list";
/// Test hook: Show all / Hide.
pub const PROBLEMS_TOGGLE_SELECTOR: &str = "graphql-problems-toggle";
/// Test hook: the expanded strip's "k of N".
pub const PROBLEMS_POSITION_SELECTOR: &str = "graphql-problems-position";

/// Test hook: the expanded list's scrollbar thumb.
pub const PROBLEMS_SCROLLBAR_SELECTOR: &str = "graphql-problems-scrollbar";

const ROW_HEIGHT_PX: f32 = 22.;
const SCROLL_THUMB_WIDTH_PX: f32 = 4.;
const SCROLL_THUMB_INSET_PX: f32 = 2.;
const SCROLL_THUMB_MIN_PX: f32 = 12.;
const COLLAPSED_HEIGHT_PX: f32 = 26.;
const STRIP_RADIUS_PX: f32 = 4.;
/// The strip's top and bottom border together.
const STRIP_BORDER_PX: f32 = 2.;
/// "Schema checks paused until the syntax is fixed" under the header.
const PAUSED_NOTE_HEIGHT_PX: f32 = 18.;
const LOCATION_WIDTH_PX: f32 = 48.;

/// One validation error, located in the query text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryDiagnostic {
    /// One-based line and column, as listed.
    pub line: usize,
    pub column: usize,
    pub message: String,
    /// The byte range underlined: the name at the position, or one character.
    pub range: Range<usize>,
}

impl QueryDiagnostic {
    /// The row's text: "Line L, col C — message".
    pub fn label(&self) -> String {
        format!("Line {}, col {} — {}", self.line, self.column, self.message)
    }
}

/// One validation run's result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Problems {
    /// Syntax first, at most [`MAX_PROBLEMS`].
    pub items: Vec<QueryDiagnostic>,
    /// More than [`MAX_PROBLEMS`] were found.
    pub capped: bool,
    /// The document does not parse, so the schema was not consulted.
    pub syntax_paused: bool,
}

/// The query editor's cached problems, the pending check and the strip's state.
#[derive(Default)]
pub(crate) struct QueryDiagnostics {
    items: Vec<QueryDiagnostic>,
    capped: bool,
    syntax_paused: bool,
    /// The query changed since `items` were computed: their ranges no longer match it.
    stale: bool,
    pending: Option<Task<()>>,
    /// The strip lists every problem instead of its summary line.
    expanded: bool,
    /// The problem F8 last moved to.
    current: Option<usize>,
    scroll: UniformListScrollHandle,
}

/// The query's problems, each with the byte range it underlines: its syntax error,
/// or — when it parses and `schema` is given — its errors against `schema`.
///
/// `Decision:` each `{{variable}}` placeholder is validated as a same-length GraphQL
/// variable reference ([`variables::as_graphql_variables`]), so offsets keep matching
/// the text. Any error still landing on a placeholder is dropped.
pub fn diagnose(schema: Option<&GraphQlSchema>, text: &str) -> Problems {
    let placeholders: Vec<Range<usize>> = variables::spans(text, &variables::ScopeStack::new())
        .into_iter()
        .map(|span| span.range)
        .collect();
    let checked = variables::as_graphql_variables(text);
    let syntax = graphql_assist::syntax_error(&checked);
    let syntax_paused = syntax.is_some();
    let found: Vec<Diagnostic> = match (syntax, schema) {
        (Some(error), _) => vec![error],
        (None, Some(schema)) => graphql_assist::validate(schema, &checked),
        (None, None) => Vec::new(),
    };
    let mut items: Vec<QueryDiagnostic> = found
        .into_iter()
        .map(|diagnostic| locate(text, diagnostic))
        .filter(|diagnostic| {
            !placeholders.iter().any(|placeholder| {
                diagnostic.range.start < placeholder.end && placeholder.start < diagnostic.range.end
            })
        })
        .take(MAX_PROBLEMS + 1)
        .collect();
    let capped = items.len() > MAX_PROBLEMS;
    items.truncate(MAX_PROBLEMS);
    Problems {
        items,
        capped,
        syntax_paused,
    }
}

fn locate(text: &str, diagnostic: Diagnostic) -> QueryDiagnostic {
    let start = offset_of(text, diagnostic.line, diagnostic.column);
    let name_end = text
        .get(start..)
        .map(|rest| {
            rest.char_indices()
                .find(|(_, character)| !(character.is_alphanumeric() || *character == '_'))
                .map_or(rest.len(), |(index, _)| index)
        })
        .unwrap_or(0);
    let range = if name_end > 0 {
        start..start + name_end
    } else if let Some(character) = text.get(start..).and_then(|rest| rest.chars().next()) {
        start..start + character.len_utf8()
    } else {
        // At the end of the text (a syntax error there): the last character.
        let before = text
            .get(..start)
            .and_then(|head| head.char_indices().next_back())
            .map_or(start, |(index, _)| index);
        before..start
    };
    QueryDiagnostic {
        line: diagnostic.line,
        column: diagnostic.column,
        message: diagnostic.message,
        range,
    }
}

/// The byte offset of a one-based line and character column, clamped to the text.
fn offset_of(text: &str, line: usize, column: usize) -> usize {
    let mut line_start = 0;
    for _ in 1..line.max(1) {
        match text.get(line_start..).and_then(|rest| rest.find('\n')) {
            Some(newline) => line_start += newline + 1,
            None => return text.len(),
        }
    }
    let line_text = text
        .get(line_start..)
        .map(|rest| rest.split('\n').next().unwrap_or(rest))
        .unwrap_or("");
    let within = line_text
        .char_indices()
        .nth(column.saturating_sub(1))
        .map_or(line_text.len(), |(index, _)| index);
    line_start + within
}

fn underline_style(cx: &App) -> HighlightStyle {
    let error = cx.theme().status().error;
    HighlightStyle {
        underline: Some(UnderlineStyle {
            color: Some(error),
            thickness: px(1.),
            wavy: true,
        }),
        ..HighlightStyle::default()
    }
}

impl GraphQlEditor {
    /// The cached validation errors, in document order (syntax first), at most
    /// [`MAX_PROBLEMS`].
    pub fn query_diagnostics(&self) -> &[QueryDiagnostic] {
        &self.diagnostics.items
    }

    /// The problems strip's count: "1 problem", "150 problems" or "200+ problems".
    pub fn problem_summary(&self) -> String {
        let count = self.diagnostics.items.len();
        match (count, self.diagnostics.capped) {
            (_, true) => format!("{MAX_PROBLEMS}+ problems"),
            (1, false) => String::from("1 problem"),
            (count, false) => format!("{count} problems"),
        }
    }

    /// The problem F8 and the strip's arrows last went to.
    pub fn current_problem(&self) -> Option<usize> {
        self.diagnostics.current
    }

    /// Whether the strip lists every problem rather than its one-line summary.
    pub fn problems_expanded(&self) -> bool {
        self.diagnostics.expanded
    }

    /// Whether schema checks wait for a syntax error to be fixed.
    pub fn schema_checks_paused(&self) -> bool {
        self.diagnostics.syntax_paused
    }

    /// Validate the query after [`VALIDATION_DEBOUNCE`]; a later call restarts the
    /// wait. An empty document and a tab with no schema are not checked; after a failed
    /// fetch only the syntax is.
    pub(crate) fn schedule_validation(&mut self, cx: &mut Context<Self>) {
        // An empty document is the "Start a query" state, never a problem.
        if self.draft().query.trim().is_empty() {
            self.diagnostics.pending = None;
            self.set_problems(Problems::default(), cx);
            return;
        }
        let schema = self.schema();
        let syntax_only = matches!(self.schema_status(), SchemaStatus::Failed(_));
        if schema.is_none() && !syntax_only {
            self.diagnostics.pending = None;
            self.set_problems(Problems::default(), cx);
            return;
        }
        let timer = cx.background_executor().timer(VALIDATION_DEBOUNCE);
        self.diagnostics.pending = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let Ok(text) = this.update(cx, |editor, cx| editor.query_input().read(cx).text())
            else {
                return;
            };
            let (checked, checked_schema) = (text.clone(), schema.clone());
            let problems = cx
                .background_spawn(async move { diagnose(checked_schema.as_deref(), &checked) })
                .await;
            this.update(cx, |editor, cx| {
                editor.diagnostics.pending = None;
                let current = editor.query_input().read(cx).text();
                let same_schema = match (editor.schema(), &schema) {
                    (Some(now), Some(checked)) => Arc::ptr_eq(&now, checked),
                    (None, None) => true,
                    _ => false,
                };
                if current == text && same_schema {
                    editor.set_problems(problems, cx);
                }
            })
            .ok();
        }));
    }

    fn set_problems(&mut self, problems: Problems, cx: &mut Context<Self>) {
        // Always repaint: an edit (even to equal text) may have cleared the spans.
        self.diagnostics.stale = false;
        self.diagnostics.capped = problems.capped;
        self.diagnostics.syntax_paused = problems.syntax_paused;
        self.diagnostics.items = problems.items;
        let count = self.diagnostics.items.len();
        self.diagnostics.current = self.diagnostics.current.filter(|index| *index < count);
        if count == 0 {
            self.diagnostics.expanded = false;
        }
        let ranges: Vec<Range<usize>> = self
            .diagnostics
            .items
            .iter()
            .map(|item| item.range.clone())
            .collect();
        self.underline(ranges, cx);
        let lines: BTreeSet<usize> = self
            .diagnostics
            .items
            .iter()
            .map(|item| item.line.saturating_sub(1))
            .collect();
        self.query_input()
            .clone()
            .update(cx, |area, cx| area.set_marked_lines(lines, cx));
        cx.notify();
    }

    /// The query was edited: the rows' ranges are stale until the next result.
    pub(crate) fn mark_diagnostics_stale(&mut self) {
        self.diagnostics.stale = true;
    }

    /// Re-append the anchored underlines after the `{{variable}}` highlights replaced
    /// the area's spans; `kept` is what the area held before they did.
    pub(crate) fn restore_underlines(&mut self, kept: Vec<Highlight>, cx: &mut Context<Self>) {
        let ranges = kept
            .into_iter()
            .filter(|(_, style)| style.underline.is_some())
            .map(|(range, _)| range)
            .collect();
        self.underline(ranges, cx);
    }

    /// Replace the area's underlines with `ranges`, keeping its other spans.
    fn underline(&mut self, ranges: Vec<Range<usize>>, cx: &mut Context<Self>) {
        let style = underline_style(cx);
        self.query_input().clone().update(cx, |area, cx| {
            let mut spans: Vec<Highlight> = area
                .highlights()
                .iter()
                .filter(|(_, style)| style.underline.is_none())
                .cloned()
                .collect();
            spans.extend(ranges.into_iter().map(|range| (range, style)));
            area.set_highlights(spans, cx);
        });
    }

    /// The theme changed: repaint the underlines in its error colour, after the
    /// `{{variable}}` followers have re-highlighted (they drop the underlines).
    pub(crate) fn follow_theme_for_underlines(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            this.update(cx, |editor, cx| {
                let ranges = editor
                    .diagnostics
                    .items
                    .iter()
                    .map(|item| item.range.clone())
                    .collect();
                editor.underline(ranges, cx);
            })
            .ok();
        });
    }

    /// Put the caret at the `index`th diagnostic's span and focus the query.
    pub fn jump_to_diagnostic(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.diagnostics.stale {
            return;
        }
        let Some(start) = self
            .diagnostics
            .items
            .get(index)
            .map(|item| item.range.start)
        else {
            return;
        };
        self.diagnostics.current = Some(index);
        self.diagnostics
            .scroll
            .scroll_to_item(index, ScrollStrategy::Center);
        let area = self.query_input().clone();
        area.update(cx, |area, cx| area.move_caret_to(start, window, cx));
        let focus = area.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Step to the next (`forward`) or previous problem, wrapping at the ends.
    pub fn step_problem(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.diagnostics.items.len();
        if count == 0 {
            return;
        }
        let next = match (self.diagnostics.current, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
        };
        self.jump_to_diagnostic(next, window, cx);
    }

    pub(crate) fn handle_next_problem(
        &mut self,
        _: &NextProblem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_problem(true, window, cx);
    }

    pub(crate) fn handle_previous_problem(
        &mut self,
        _: &PreviousProblem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_problem(false, window, cx);
    }

    /// The problems strip's height: none without problems, its summary line folded,
    /// else the header, the paused note and up to [`MAX_VISIBLE_ROWS`] rows. The
    /// editor column reserves this so the expanded list is never squeezed.
    pub(crate) fn problems_strip_height_px(&self) -> f32 {
        let count = self.diagnostics.items.len();
        if count == 0 {
            return 0.;
        }
        if !self.diagnostics.expanded {
            return COLLAPSED_HEIGHT_PX + STRIP_BORDER_PX;
        }
        let rows = u16::try_from(count.min(MAX_VISIBLE_ROWS)).unwrap_or(5);
        let paused = if self.diagnostics.syntax_paused {
            PAUSED_NOTE_HEIGHT_PX
        } else {
            0.
        };
        COLLAPSED_HEIGHT_PX + paused + ROW_HEIGHT_PX * f32::from(rows) + STRIP_BORDER_PX
    }

    /// Show every problem, or fold the strip back to its summary line.
    pub fn set_problems_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        if self.diagnostics.expanded != expanded {
            self.diagnostics.expanded = expanded;
            cx.notify();
        }
    }

    /// The problems strip under the query editor, if there are problems.
    pub(crate) fn render_query_diagnostics(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let items = &self.diagnostics.items;
        let first = items.first()?;
        let status = cx.theme().status();
        let summary = SharedString::from(self.problem_summary());
        let strip = v_flex()
            .id(ElementId::Name(SharedString::new_static(
                QUERY_DIAGNOSTICS_SELECTOR,
            )))
            .debug_selector(|| QUERY_DIAGNOSTICS_SELECTOR.to_string())
            .role(Role::Region)
            .aria_label(summary.clone())
            .flex_none()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .bg(status.error_background)
            .border_1()
            .border_color(status.error_border)
            .rounded(px_to_rems(STRIP_RADIUS_PX));
        if !self.diagnostics.expanded {
            let first_label = SharedString::from(format!(
                "{}:{}  {}",
                first.line, first.column, first.message
            ));
            return Some(
                strip
                    .child(
                        h_flex()
                            .h(px_to_rems(COLLAPSED_HEIGHT_PX))
                            .min_w_0()
                            .items_center()
                            .gap(DynamicSpacing::Base08.rems(cx))
                            .px(DynamicSpacing::Base08.rems(cx))
                            .child(problems_icon())
                            .child(
                                div().flex_none().child(
                                    Label::new(summary)
                                        .size(LabelSize::Small)
                                        .color(Color::Error)
                                        .weight(gpui::FontWeight::MEDIUM),
                                ),
                            )
                            .child(
                                div()
                                    .id("graphql-problem-first")
                                    .debug_selector(|| "graphql-diagnostic-row-0".to_string())
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .role(Role::Button)
                                    .aria_label(problem_label(0, items.len(), first))
                                    .tooltip(
                                        Tooltip::text("Move the caret to this problem").builder(),
                                    )
                                    .on_click(cx.listener(|this, _event, window, cx| {
                                        this.jump_to_diagnostic(0, window, cx)
                                    }))
                                    .child(
                                        Label::new(first_label).size(LabelSize::Small).truncate(),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .debug_selector(|| PROBLEMS_TOGGLE_SELECTOR.to_string())
                                    .child(
                                        Button::new(
                                            PROBLEMS_TOGGLE_SELECTOR,
                                            SharedString::new_static("Show all"),
                                        )
                                        .size(ButtonSize::Compact)
                                        .style(ButtonStyle::Transparent)
                                        .label_color(Color::Error)
                                        .tooltip(Tooltip::text("List every problem"))
                                        .on_click(
                                            cx.listener(|this, _event, _window, cx| {
                                                this.set_problems_expanded(true, cx)
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let count = items.len();
        let position = self
            .diagnostics
            .current
            .map(|index| format!("{} of {}", index + 1, count));
        let visible_rows = count.min(MAX_VISIBLE_ROWS);
        let list_height = ROW_HEIGHT_PX * f32::from(u16::try_from(visible_rows).unwrap_or(5));
        let current = self.diagnostics.current;
        let list = uniform_list(
            "graphql-problem-rows",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                range
                    .filter_map(|index| {
                        let item = this.diagnostics.items.get(index)?;
                        // Problems at the same offset are told apart by their order
                        // there, not by their place in the whole list.
                        let same_start = this
                            .diagnostics
                            .items
                            .get(..index)?
                            .iter()
                            .filter(|other| other.range.start == item.range.start)
                            .count();
                        Some(render_problem_row(
                            index,
                            same_start,
                            count,
                            item,
                            current == Some(index),
                            cx,
                        ))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.diagnostics.scroll)
        .size_full();
        Some(
            strip
                // The column reserves this height, so the list keeps every visible row.
                .flex_none()
                .h(px_to_rems(self.problems_strip_height_px()))
                .child(
                    h_flex()
                        .flex_none()
                        .h(px_to_rems(COLLAPSED_HEIGHT_PX))
                        .min_w_0()
                        .items_center()
                        .gap(DynamicSpacing::Base08.rems(cx))
                        .px(DynamicSpacing::Base08.rems(cx))
                        .child(problems_icon())
                        .child(
                            Label::new(summary)
                                .size(LabelSize::Small)
                                .color(Color::Error)
                                .weight(gpui::FontWeight::MEDIUM),
                        )
                        .children(position.map(|position| {
                            div()
                                .debug_selector(|| PROBLEMS_POSITION_SELECTOR.to_string())
                                .child(
                                    Label::new(SharedString::from(position))
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                )
                        }))
                        .child(div().flex_1())
                        .child(
                            IconButton::new(
                                "graphql-problem-previous",
                                IconName::ChevronUp,
                                Tooltip::text("Previous problem (shift-F8)"),
                            )
                            .size(ButtonSize::Default)
                            .on_click(cx.listener(
                                |this, _event, window, cx| this.step_problem(false, window, cx),
                            )),
                        )
                        .child(
                            IconButton::new(
                                "graphql-problem-next",
                                IconName::ChevronDown,
                                Tooltip::text("Next problem (F8)"),
                            )
                            .size(ButtonSize::Default)
                            .on_click(cx.listener(
                                |this, _event, window, cx| this.step_problem(true, window, cx),
                            )),
                        )
                        .child(
                            Label::new(SharedString::new_static("F8"))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(
                            div()
                                .debug_selector(|| PROBLEMS_TOGGLE_SELECTOR.to_string())
                                .child(
                                    Button::new(
                                        PROBLEMS_TOGGLE_SELECTOR,
                                        SharedString::new_static("Hide"),
                                    )
                                    .size(ButtonSize::Compact)
                                    .style(ButtonStyle::Transparent)
                                    .label_color(Color::Error)
                                    .tooltip(Tooltip::text("Fold the list to one line"))
                                    .on_click(cx.listener(
                                        |this, _event, _window, cx| {
                                            this.set_problems_expanded(false, cx)
                                        },
                                    )),
                                ),
                        ),
                )
                .when(self.diagnostics.syntax_paused, |strip| {
                    strip.child(
                        div()
                            .flex_none()
                            .h(px_to_rems(PAUSED_NOTE_HEIGHT_PX))
                            .min_w_0()
                            .px(DynamicSpacing::Base08.rems(cx))
                            .child(
                                Label::new(SharedString::new_static(
                                    "Schema checks paused until the syntax is fixed",
                                ))
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                            ),
                    )
                })
                .child(
                    div()
                        .id(ElementId::Name(SharedString::new_static(
                            PROBLEMS_LIST_SELECTOR,
                        )))
                        .debug_selector(|| PROBLEMS_LIST_SELECTOR.to_string())
                        .role(Role::List)
                        .aria_label(SharedString::from(format!("{count} problems")))
                        .w_full()
                        .flex_none()
                        .h(px_to_rems(list_height))
                        .relative()
                        .child(list)
                        .children(self.render_problems_scrollbar(count, list_height, cx)),
                )
                .into_any_element(),
        )
    }
}

impl GraphQlEditor {
    /// A thin thumb along the list's right edge once there are more rows than show.
    fn render_problems_scrollbar(
        &self,
        count: usize,
        list_height: f32,
        cx: &App,
    ) -> Option<AnyElement> {
        if count <= MAX_VISIBLE_ROWS {
            return None;
        }
        let total = ROW_HEIGHT_PX * f32::from(u16::try_from(count).unwrap_or(u16::MAX));
        let scroll_top = -f32::from(self.diagnostics.scroll.0.borrow().base_handle.offset().y);
        let thumb = (list_height * list_height / total).max(SCROLL_THUMB_MIN_PX);
        let travel = (total - list_height).max(1.);
        let top = (scroll_top / travel).clamp(0., 1.) * (list_height - thumb);
        Some(
            div()
                .debug_selector(|| PROBLEMS_SCROLLBAR_SELECTOR.to_string())
                .absolute()
                .right(px_to_rems(SCROLL_THUMB_INSET_PX))
                .top(px_to_rems(top))
                .w(px_to_rems(SCROLL_THUMB_WIDTH_PX))
                .h(px_to_rems(thumb))
                .rounded_full()
                .bg(cx.theme().colors().scrollbar_thumb_background)
                .into_any_element(),
        )
    }
}

/// The strip's leading alert icon.
fn problems_icon() -> Icon {
    Icon::new(IconName::CircleAlert)
        .size(IconSize::Small)
        .color(Color::Error)
}

/// "problem 3 of 128: Syntax Error: …" — a row's accessible name.
fn problem_label(index: usize, count: usize, item: &QueryDiagnostic) -> SharedString {
    SharedString::from(format!(
        "problem {} of {count}: {}",
        index + 1,
        item.message
    ))
}

/// One 22 px row of the expanded strip: "line:col" and the message on one line.
///
/// The row's id is its byte offset (and its order among problems at that offset), not
/// its index: a refresh that adds or drops a problem above it keeps a focused row
/// focused.
fn render_problem_row(
    index: usize,
    same_start: usize,
    count: usize,
    item: &QueryDiagnostic,
    current: bool,
    cx: &mut Context<GraphQlEditor>,
) -> AnyElement {
    let colors = cx.theme().colors();
    let selector = format!("graphql-diagnostic-row-{index}");
    h_flex()
        .id(ElementId::Name(SharedString::from(format!(
            "graphql-problem-{}-{}",
            item.range.start, same_start
        ))))
        .debug_selector(move || selector.clone())
        .focusable()
        .tab_stop(true)
        .role(Role::ListItem)
        .aria_label(problem_label(index, count, item))
        .aria_selected(current)
        .h(px_to_rems(ROW_HEIGHT_PX))
        .w_full()
        .min_w_0()
        .items_center()
        .gap(DynamicSpacing::Base12.rems(cx))
        .px(DynamicSpacing::Base08.rems(cx))
        .cursor_pointer()
        .when(current, |row| row.bg(colors.element_selected))
        .when(!current, |row| {
            row.hover(|row| row.bg(colors.ghost_element_hover))
        })
        .focus_visible(|row| row.border_1().border_color(colors.border_focused))
        .on_click(
            cx.listener(move |this, _event, window, cx| this.jump_to_diagnostic(index, window, cx)),
        )
        .on_key_down(
            cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.jump_to_diagnostic(index, window, cx);
                    cx.stop_propagation();
                }
            }),
        )
        .child(
            div().flex_none().w(px_to_rems(LOCATION_WIDTH_PX)).child(
                Label::new(SharedString::from(format!("{}:{}", item.line, item.column)))
                    .size(LabelSize::Small)
                    .content_font(),
            ),
        )
        .child(
            div().flex_1().min_w_0().overflow_hidden().child(
                Label::new(SharedString::from(item.message.clone()))
                    .size(LabelSize::Small)
                    .truncate(),
            ),
        )
        .into_any_element()
}

#[cfg(test)]
#[path = "graphql_diagnostics_timing_tests.rs"]
mod timing_tests;
