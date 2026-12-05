//! `{{variable}}` highlighting in the request fields (PRD REQ-VAR-03): every
//! placeholder a field holds paints green when it resolves, red when nothing resolves
//! it, and masked when it names a secret — recomputed when the field's text or the
//! scopes change.
//!
//! The spans come from [`variables::spans`] (never a re-parse of `{{…}}`), and their
//! byte ranges are the placeholders' ranges in the text the field holds: every field
//! edits the raw template — URL, cells, inputs and the raw body alike — so no field
//! needs a range mapping.
//!
//! `Decision:` "masked" is a distinct style, not hidden characters — highlights
//! cannot replace the text they describe — so a secret paints as muted text on a
//! mask-like block (`text_muted` on `element_background`, a contrast-tested pair of
//! existing tokens; no token is added). The hover that shows a value (masked, with a
//! reveal toggle) is the work, not this module's.
//!
//! `Decision:` nothing outside tests calls [`RequestEditor::set_scopes`] yet — the
//! environment wire owns the active scopes and pushes them here. Until then the
//! stack is empty and every name is unresolved, which is the truth: no scope resolves
//! them. A whole-request replacement (the cURL import's `replace_request`) rebuilds the
//! field entities with the empty default, so `curl_paste` pushes the editor's scopes
//! into the rebuilt fields again — the editor's own stack survives a replacement
//! and the fields must follow it.
//!
//! `Decision:` the send resolves against these very scopes (`send`): highlighting,
//! the pre-send check and the request on the wire all read one variable set.
//!

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{AnyWeakEntity, App, Context, Entity, EntityId, Global, HighlightStyle, Subscription};
use text_input::{Highlight, TextArea, TextInput};
use ui::prelude::ActiveTheme;
use variables::{ScopeStack, SpanState, spans};

use crate::RequestEditor;
use crate::key_value_table::{KeyValueTable, RowField};

/// The highlight spans for a field's `text` against `scopes`: one span per
/// placeholder, styled by its [`SpanState`] (REQ-VAR-03).
fn highlights_for(text: &str, scopes: &ScopeStack, cx: &App) -> Vec<Highlight> {
    spans(text, scopes)
        .into_iter()
        .map(|span| (span.range, style_for(span.state, cx)))
        .collect()
}

/// How one placeholder paints: resolved green, unresolved red, secret masked — every
/// color a theme token (AGENTS.md › GPUI).
fn style_for(state: SpanState, cx: &App) -> HighlightStyle {
    let colors = cx.theme().colors();
    match state {
        SpanState::Resolved => HighlightStyle {
            color: Some(colors.variable_resolved),
            ..HighlightStyle::default()
        },
        SpanState::Unresolved => HighlightStyle {
            color: Some(colors.variable_unresolved),
            ..HighlightStyle::default()
        },
        SpanState::Secret => HighlightStyle {
            color: Some(colors.text_muted),
            background_color: Some(colors.element_background),
            ..HighlightStyle::default()
        },
    }
}

/// Every field highlighted so far, with the scopes it was last highlighted against, so
/// a theme switch can repaint the spans in the new theme's colours: the spans carry
/// concrete colours, copied from the theme when they were computed.
#[derive(Default)]
struct ThemeFollowers {
    fields: HashMap<EntityId, (AnyWeakEntity, ScopeStack)>,
    _theme_subscription: Option<Subscription>,
}

impl Global for ThemeFollowers {}

/// Remember `field` so the next theme change re-highlights it against `scopes`. The
/// first call starts observing the theme; the subscription lives in the global.
fn follow_theme(field: AnyWeakEntity, scopes: &ScopeStack, cx: &mut App) {
    if !cx.has_global::<ThemeFollowers>() {
        let subscription = cx.observe_global::<theme::ThemeStore>(rehighlight_followers);
        cx.set_global(ThemeFollowers {
            fields: HashMap::new(),
            _theme_subscription: Some(subscription),
        });
    }
    cx.global_mut::<ThemeFollowers>()
        .fields
        .insert(field.entity_id(), (field, scopes.clone()));
}

/// Re-highlight every live follower with the now-active theme, dropping the released.
fn rehighlight_followers(cx: &mut App) {
    let fields: Vec<(AnyWeakEntity, ScopeStack)> = cx
        .global_mut::<ThemeFollowers>()
        .fields
        .drain()
        .map(|(_, field)| field)
        .collect();
    for (field, scopes) in fields {
        let Some(field) = field.upgrade() else {
            continue;
        };
        if let Ok(input) = field.clone().downcast::<TextInput>() {
            apply_to_input(&input, &scopes, cx);
        } else if let Ok(area) = field.downcast::<TextArea>() {
            apply_to_area(&area, &scopes, cx);
        }
    }
}

/// Re-highlight one single-line field against `scopes`, and again whenever the
/// theme changes.
pub fn apply_to_input(input: &Entity<TextInput>, scopes: &ScopeStack, cx: &mut App) {
    input.update(cx, |input, cx| {
        let highlights = highlights_for(&input.text(), scopes, cx);
        input.set_highlights(highlights, cx);
    });
    follow_theme(input.downgrade().into(), scopes, cx);
}

/// Re-highlight one multi-line field against `scopes`, and again whenever the theme
/// changes.
pub fn apply_to_area(area: &Entity<TextArea>, scopes: &ScopeStack, cx: &mut App) {
    area.update(cx, |area, cx| {
        let highlights = highlights_for(&area.text(), scopes, cx);
        area.set_highlights(highlights, cx);
    });
    follow_theme(area.downgrade().into(), scopes, cx);
}

/// Re-highlight the key and value cells of a key/value table against `scopes` — the
/// columns a params or headers row sends. `Decision:` description cells stay plain: a
/// description is documentation, never part of a request (REQ-HTTP-02).
pub fn apply_to_table(table: &Entity<KeyValueTable>, scopes: &ScopeStack, cx: &mut App) {
    for (field, input) in table.read(cx).cell_inputs() {
        if matches!(field, RowField::Key | RowField::Value) {
            apply_to_input(&input, scopes, cx);
        }
    }
}

impl RequestEditor {
    /// The scopes every request field highlights its `{{variables}}` against
    /// (REQ-VAR-03) — see the module docs for who calls this and when.
    pub fn set_scopes(&mut self, scopes: ScopeStack, cx: &mut Context<Self>) {
        self.scopes = Arc::new(scopes);
        self.refresh_highlights(cx);
    }

    /// Push the current scopes into every field; each one re-highlights what it
    /// edits. Called when the scopes change and after a whole-request replacement
    /// rebuilds the fields (`curl_paste`'s `replace_request`), which would
    /// otherwise hold the empty default. Never called from `render` — highlights are
    /// computed when state changes (AGENTS.md › GPUI).
    pub(super) fn refresh_highlights(&mut self, cx: &mut Context<Self>) {
        // A whole-request replacement lands here too: the tab badges follow the draft.
        self.refresh_tab_badges(cx);
        self.refresh_variable_line(cx);
        let scopes = self.scopes.clone();
        self.url_bar
            .update(cx, |bar, cx| bar.set_scopes(scopes.clone(), cx));
        self.params
            .update(cx, |params, cx| params.set_scopes(scopes.clone(), cx));
        self.headers
            .update(cx, |headers, cx| headers.set_scopes(scopes.clone(), cx));
        self.body_tab
            .update(cx, |tab, cx| tab.set_scopes(scopes.clone(), cx));
        self.auth_tab
            .update(cx, |tab, cx| tab.set_scopes(scopes.clone(), cx));
    }
}

#[cfg(test)]
#[path = "variable_highlight_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "variable_highlight_theme_tests.rs"]
mod theme_tests;
