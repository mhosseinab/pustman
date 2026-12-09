//! The read-only item diff tab (REQ-COLLAB-04): what a changed request looks like
//! between HEAD and the working tree. Layout, copy and states follow the Figma board
//! "SPEC · Git · Item diff" (95:1275): a header with the status letter, name and path;
//! changed fields as old → new rows; free text (body, scripts) as a line diff; and a raw
//! line diff under a warning banner when the file does not parse as a request.
//!
//! Every value shown comes from [`ItemDiff`], which `item_diff` has already passed
//! through `api_model`'s redaction: the view never sees a secret in the clear, and it
//! only ever draws the display strings it derives once, at construction.

use std::path::{Path, PathBuf};

use api_model::MASK;
use gpui::{App, Context, ElementId, EntityId, FocusHandle, Focusable, KeyDownEvent, Role, Window};
use ui::prelude::*;
use workspace::{Item, Pane};

use crate::item_diff::{DiffContent, DiffLine, FieldValues, ItemDiff, LineTag};

/// A line of a line diff: its fixed height, so the block virtualizes.
const LINE_HEIGHT_PX: f32 = 20.;
/// The field-name column of the FIELDS table (board 95:1275).
const FIELD_LABEL_WIDTH_PX: f32 = 160.;
/// The cap on a value chip's width; longer values truncate with the full value in a tooltip.
const VALUE_MAX_WIDTH_PX: f32 = 360.;

/// What an absent side of a field reads as (the board's "—").
pub(crate) const ABSENT: &str = "\u{2014}";

/// Test hooks (`VisualTestContext::debug_bounds`).
pub(crate) const DIFF_VIEW_ID: &str = "git-diff-view";
pub(crate) const PARSE_ERROR_ID: &str = "git-diff-parse-error";
pub(crate) const NO_FIELD_CHANGES_ID: &str = "git-diff-no-field-changes";

/// Whether the item was added, modified or deleted, from which sides exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiffStatus {
    Added,
    Modified,
    Deleted,
}

impl DiffStatus {
    fn of(diff: &ItemDiff) -> Self {
        match (diff.has_old, diff.has_new) {
            (false, _) => Self::Added,
            (true, false) => Self::Deleted,
            (true, true) => Self::Modified,
        }
    }

    /// The letter, its colour and the word, so colour is never the only signal. Colours
    /// are the theme's status tokens: created = success, deleted = error, modified =
    /// warning (the panel's mapping).
    fn letter(self) -> (&'static str, Color, &'static str) {
        match self {
            Self::Added => ("A", Color::Success, "Added"),
            Self::Modified => ("M", Color::Warning, "Modified"),
            Self::Deleted => ("D", Color::Error, "Deleted"),
        }
    }
}

/// One old → new row of the FIELDS table, as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FieldRow {
    pub label: String,
    pub old: String,
    pub new: String,
}

/// A line-diff block (BODY, SCRIPTS or RAW), as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LineBlock {
    pub title: String,
    pub lines: Vec<DiffLine>,
}

/// A value as drawn: "—" when absent, and a masked value marked as a secret (board
/// 95:1275), so the mask never reads as literal dots.
fn shown_value(value: Option<String>) -> String {
    match value {
        None => ABSENT.to_owned(),
        Some(value) if value.contains(MASK) => format!("{value} (secret)"),
        Some(value) => value,
    }
}

/// The field name the board shows: `URL`, `Header · Authorization`.
fn field_label(field: &str) -> String {
    let (kind, key) = match field.strip_prefix("path variable ") {
        Some(key) => ("path variable", Some(key)),
        None => match field.split_once(' ') {
            Some((kind, key)) => (kind, Some(key)),
            None => (field, None),
        },
    };
    let kind = match kind {
        "url" => "URL".to_owned(),
        "path variable" => "Path variable".to_owned(),
        other => {
            let mut characters = other.chars();
            characters
                .next()
                .map(|first| first.to_uppercase().chain(characters).collect())
                .unwrap_or_default()
        }
    };
    match key {
        Some(key) => format!("{kind} \u{b7} {key}"),
        None => kind,
    }
}

/// The read-only diff of one item, opened as a tab in the editor area.
pub struct ItemDiffView {
    name: String,
    path: PathBuf,
    status: DiffStatus,
    parse_error: Option<String>,
    fields: Vec<FieldRow>,
    blocks: Vec<LineBlock>,
    focus_handle: FocusHandle,
    /// Where Escape sends the keyboard back to: the panel row the diff was opened from.
    return_focus: Option<FocusHandle>,
    /// The pane holding this tab, so Escape can close it.
    pane: Option<gpui::WeakEntity<Pane>>,
}

impl ItemDiffView {
    pub(crate) fn new(
        name: String,
        diff: ItemDiff,
        return_focus: Option<FocusHandle>,
        cx: &mut Context<Self>,
    ) -> Self {
        let status = DiffStatus::of(&diff);
        let mut fields = Vec::new();
        let mut blocks = Vec::new();
        let mut parse_error = None;
        match diff.content {
            DiffContent::Fields(changes) => {
                for change in changes {
                    match change.values {
                        FieldValues::Value { old, new } => fields.push(FieldRow {
                            label: field_label(&change.field),
                            old: shown_value(old),
                            new: shown_value(new),
                        }),
                        // An absent side and an empty one differ but show nothing.
                        FieldValues::Lines(lines) if lines.is_empty() => {}
                        FieldValues::Lines(lines) => blocks.push(LineBlock {
                            title: change.field.to_uppercase(),
                            lines,
                        }),
                    }
                }
            }
            // A side too large or binary: say why, and draw no lines.
            DiffContent::Raw { lines, error } if lines.is_empty() => {
                parse_error = Some(format!("No diff is shown: {error}."));
            }
            DiffContent::Raw { lines, error } => {
                parse_error = Some(format!(
                    "This file could not be read as a request ({error}). Showing the raw text diff."
                ));
                blocks.push(LineBlock {
                    title: "RAW".to_owned(),
                    lines,
                });
            }
        }
        Self {
            name,
            path: diff.path,
            status,
            parse_error,
            fields,
            blocks,
            focus_handle: cx.focus_handle().tab_stop(true),
            return_focus,
            pane: None,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn set_pane(&mut self, pane: gpui::WeakEntity<Pane>) {
        self.pane = Some(pane);
    }

    #[cfg(test)]
    pub(crate) fn field_rows(&self) -> &[FieldRow] {
        &self.fields
    }

    #[cfg(test)]
    pub(crate) fn line_blocks(&self) -> &[LineBlock] {
        &self.blocks
    }

    #[cfg(test)]
    pub(crate) fn parse_error(&self) -> Option<&str> {
        self.parse_error.as_deref()
    }

    /// Escape: close this tab and hand the keyboard back to the row it came from.
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "escape" || event.keystroke.modifiers.modified() {
            return;
        }
        cx.stop_propagation();
        let entity_id: EntityId = cx.entity_id();
        let pane = self.pane.as_ref().and_then(|pane| pane.upgrade());
        let return_focus = self.return_focus.clone();
        // Deferred: this view is being updated, and the pane drops it. The refocus runs
        // after the close, or the pane's own focus handling on close takes it back.
        window.defer(cx, move |window, cx| {
            if let Some(pane) = pane {
                pane.update(cx, |pane, cx| pane.close_tab(entity_id, cx));
            }
            if let Some(focus) = &return_focus {
                window.focus(focus, cx);
            }
        });
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let (letter, color, word) = self.status.letter();
        let path = self.path.display().to_string();
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base08.rems(cx))
            .px(DynamicSpacing::Base12.rems(cx))
            .py(DynamicSpacing::Base08.rems(cx))
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .child(
                Label::new(letter)
                    .size(LabelSize::Small)
                    .color(color)
                    .content_font(),
            )
            .child(div().flex_none().child(Label::new(self.name.clone())))
            .child(
                div()
                    .id("git-diff-path")
                    .flex_1()
                    .min_w_0()
                    .tooltip(Tooltip::text(path.clone()).builder())
                    .child(
                        Label::new(path)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    ),
            )
            .child(
                Label::new(format!("{word} \u{b7} read-only"))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn section_title(title: String) -> AnyElement {
        Label::new(title)
            .size(LabelSize::XSmall)
            .color(Color::Muted)
            .into_any_element()
    }

    /// One value chip: deleted or created colours, truncating long values with the full
    /// value in a tooltip.
    fn value_chip(id: ElementId, text: String, old: bool, cx: &App) -> AnyElement {
        let status = cx.theme().status();
        let (foreground, background) = match (old, text == ABSENT) {
            (_, true) => (Color::Muted, status.error_background),
            (true, false) => (Color::Error, status.error_background),
            (false, false) => (Color::Success, status.success_background),
        };
        let selector = id.to_string();
        div()
            .id(id)
            .debug_selector(move || selector)
            .flex_shrink_1()
            .min_w_0()
            .max_w(px_to_rems(VALUE_MAX_WIDTH_PX))
            .px(DynamicSpacing::Base04.rems(cx))
            .rounded_sm()
            .bg(background)
            .tooltip(Tooltip::text(text.clone()).builder())
            .child(
                Label::new(text)
                    .size(LabelSize::Small)
                    .color(foreground)
                    .content_font()
                    .truncate(),
            )
            .into_any_element()
    }

    fn render_fields(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut section = v_flex()
            .w_full()
            .gap(DynamicSpacing::Base08.rems(cx))
            .child(Self::section_title("FIELDS".to_owned()));
        if self.fields.is_empty() {
            section = section.child(
                div()
                    .debug_selector(|| NO_FIELD_CHANGES_ID.to_owned())
                    .child(
                        Label::new("No field changes")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            );
        }
        for row in &self.fields {
            // Field names are unique per diff: the stable key of the row.
            let key = format!("git-diff-field-{}", row.label);
            section = section.child(
                h_flex()
                    .id(ElementId::from(SharedString::from(key.clone())))
                    .debug_selector({
                        let key = key.clone();
                        move || key
                    })
                    .role(Role::Row)
                    .aria_label(format!("{}: {} changed to {}", row.label, row.old, row.new))
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .child(
                        div().flex_none().w(px_to_rems(FIELD_LABEL_WIDTH_PX)).child(
                            Label::new(row.label.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    )
                    .child(Self::value_chip(
                        ElementId::from(SharedString::from(format!("{key}-old"))),
                        row.old.clone(),
                        true,
                        cx,
                    ))
                    .child(
                        Label::new("\u{2192}")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .child(Self::value_chip(
                        ElementId::from(SharedString::from(format!("{key}-new"))),
                        row.new.clone(),
                        false,
                        cx,
                    )),
            );
        }
        section.into_any_element()
    }

    fn render_line(&self, block: usize, index: usize, cx: &App) -> AnyElement {
        let Some(line) = self
            .blocks
            .get(block)
            .and_then(|block| block.lines.get(index))
        else {
            return div().into_any_element();
        };
        let status = cx.theme().status();
        let (prefix, color, background) = match line.tag {
            LineTag::Unchanged => (" ", Color::Default, None),
            LineTag::Deleted => ("-", Color::Error, Some(status.error_background)),
            LineTag::Inserted => ("+", Color::Success, Some(status.success_background)),
        };
        h_flex()
            .debug_selector(move || format!("git-diff-line-{block}-{index}"))
            .h(px_to_rems(LINE_HEIGHT_PX))
            .w_full()
            .min_w_0()
            .px(DynamicSpacing::Base08.rems(cx))
            .gap(DynamicSpacing::Base12.rems(cx))
            .when_some(background, |row, background| row.bg(background))
            .child(
                Label::new(prefix)
                    .size(LabelSize::Small)
                    .color(color)
                    .content_font(),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Label::new(line.text.clone())
                        .size(LabelSize::Small)
                        .color(color)
                        .content_font()
                        .truncate(),
                ),
            )
            .into_any_element()
    }

    fn render_block(&self, block_index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(block) = self.blocks.get(block_index) else {
            return div().into_any_element();
        };
        let title = block.title.clone();
        let count = block.lines.len();
        // At most as tall as its lines; it shares the rest of the tab and scrolls.
        let lines_height = f32::from(u16::try_from(count).unwrap_or(u16::MAX)) * LINE_HEIGHT_PX;
        v_flex()
            .w_full()
            .flex_shrink_1()
            .min_h_0()
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(Self::section_title(title.clone()))
            .child(
                div()
                    .id(SharedString::from(format!("git-diff-block-{block_index}")))
                    .w_full()
                    .h(px_to_rems(lines_height))
                    .flex_shrink_1()
                    .min_h_0()
                    .rounded_sm()
                    .bg(cx.theme().colors().editor_background)
                    .role(Role::Group)
                    .aria_label(format!("{title} line diff"))
                    .child(VirtualList::new(
                        SharedString::from(format!("git-diff-lines-{title}")),
                        count,
                        // The diff is read-only: lines never reorder, so the index is stable.
                        move |index| {
                            ElementId::from(SharedString::from(format!(
                                "git-diff-line-{block_index}-{index}"
                            )))
                        },
                        cx.processor(move |this, index: usize, _window, cx| {
                            this.render_line(block_index, index, cx)
                        }),
                    )),
            )
            .into_any_element()
    }
}

impl Focusable for ItemDiffView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for ItemDiffView {
    fn tab_title(&self, _cx: &App) -> SharedString {
        format!("Diff \u{b7} {}", self.name).into()
    }
}

impl Render for ItemDiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.render_header(cx);
        let fields = (self.parse_error.is_none()).then(|| self.render_fields(cx));
        let blocks: Vec<AnyElement> = (0..self.blocks.len())
            .map(|index| self.render_block(index, cx))
            .collect();
        let status = cx.theme().status();
        v_flex()
            .id(DIFF_VIEW_ID)
            .debug_selector(|| DIFF_VIEW_ID.to_owned())
            .track_focus(&self.focus_handle)
            .role(Role::Document)
            .aria_label(format!("Diff of {}, read-only", self.name))
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .font_ui(cx)
            .bg(cx.theme().colors().panel_background)
            .child(header)
            .when_some(self.parse_error.clone(), |view, error| {
                view.child(
                    div()
                        .id(PARSE_ERROR_ID)
                        .debug_selector(|| PARSE_ERROR_ID.to_owned())
                        .w_full()
                        .px(DynamicSpacing::Base12.rems(cx))
                        .py(DynamicSpacing::Base06.rems(cx))
                        .bg(status.warning_background)
                        .role(Role::Alert)
                        .aria_label(SharedString::from(error.clone()))
                        .child(
                            Label::new(error)
                                .size(LabelSize::Small)
                                .color(Color::Warning),
                        ),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(DynamicSpacing::Base12.rems(cx))
                    .gap(DynamicSpacing::Base16.rems(cx))
                    .children(fields)
                    .children(blocks),
            )
    }
}

#[cfg(test)]
#[path = "diff_view_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "diff_view_focus_tests.rs"]
mod focus_tests;
