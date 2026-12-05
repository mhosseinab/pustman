//! The command palette (PRD REQ-UI-05): every action the user can dispatch where they
//! were, with the keys the active keymap gives it, in one fuzzy-searchable modal.
//!
//! `Decision:` the palette is a [`Picker`] with a [`PaletteDelegate`], hosted by the
//! workspace's modal layer (design screen S15 "Search and command overlay", requirement
//! R15): each row is the action's humanized name and its live [`KeyBinding`] hint, and
//! confirming a row dispatches that action after the modal closes so it travels from the
//! focus the modal restored. The picker draws the surface; this module is only the list.
//!
//! `Decision:` `palette::Toggle` is answered by an app-level handler ([`init`]) and not
//! by an element listener: `Workspace` registers actions in its own `render` and this
//! crate does not reach into `crates/workspace` or `crates/pustman`, so there is no element of
//! ours to hang a listener on. The handler collects [`Window::available_actions`] before
//! the palette takes focus, so the list is what the user could dispatch where they were
//! and not what the query field can.

use gpui::{
    Action, App, Context, DismissEvent, ElementId, FontWeight, Global, HighlightStyle,
    SharedString, StyledText, Window,
};
use pustman_actions::palette;
use ui::prelude::*;
use workspace::{ModalPlacement, ModalView, Workspace};

use crate::picker::{self, Picker, PickerDelegate};

/// One palette row: the action to dispatch and the name it is listed under. The
/// keybinding hint is read from the keymap at render time ([`Self::binding_text`]), so it
/// cannot go stale when the user rebinds a key.
pub struct PaletteEntry {
    action: Box<dyn Action>,
    name: String,
}

impl PaletteEntry {
    /// The name the row shows: `request::Send` → "Request: Send".
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The action confirming this row dispatches.
    pub fn action(&self) -> &dyn Action {
        self.action.as_ref()
    }

    /// The keys the active keymap binds to this action on this platform, spelled the way
    /// [`KeyBinding`] renders them ([`None`] when nothing is bound).
    pub fn binding_text(&self, window: &Window, cx: &App) -> Option<String> {
        KeyBinding::from_keymap(self.action.as_ref()).keystroke_text(window, cx)
    }
}

/// How recently each action was confirmed from the palette: the rows the palette opens
/// with list the most recently used actions first (design S15/R15; `postman-screens.md`:
/// "Recently used actions first"), then the rest alphabetically.
///
/// `Decision:` recency is a per-session app [`Global`], not persisted. It only reorders
/// rows the query and keymap already order otherwise, so it is a convenience rather
/// than user data; persisting it is a `storage` decision for a later change.
#[derive(Default)]
struct PaletteUsage {
    recent: Vec<String>,
}

impl Global for PaletteUsage {}

impl PaletteUsage {
    /// Note that `action_name` was just used: it moves to the front of the recency list.
    fn record(&mut self, action_name: &str) {
        self.recent.retain(|used| used != action_name);
        self.recent.insert(0, action_name.to_owned());
    }

    /// How recently `action_name` was used: 0 is the most recent, [`NEVER_USED`] when it
    /// was never confirmed.
    fn recency(&self, action_name: &str) -> usize {
        self.recent
            .iter()
            .position(|used| used == action_name)
            .unwrap_or(NEVER_USED)
    }
}

/// The recency of an action the palette has recorded nothing about: it sorts behind
/// every used action.
const NEVER_USED: usize = usize::MAX;

/// The recency of `action_name` under `usage` — [`NEVER_USED`] before the palette has
/// recorded anything.
fn recency_of(usage: Option<&PaletteUsage>, action_name: &str) -> usize {
    usage.map_or(NEVER_USED, |usage| usage.recency(action_name))
}

/// The delegate behind the command palette: every dispatchable action, most recently
/// used first and then sorted by name, fuzzy-filtered by [`crate::fuzzy`] against the
/// query.
pub struct PaletteDelegate {
    entries: Vec<PaletteEntry>,
    matches: Vec<usize>,
    /// The matched characters of each match (char indices into its name), parallel to
    /// `matches`; empty while the query is.
    match_positions: Vec<Vec<usize>>,
    selected: usize,
}

impl PaletteDelegate {
    /// The palette over `actions` — everything the user could dispatch where they were,
    /// minus the palette's own mechanics, in row order: the most recently used actions
    /// first (design S15/R15), the rest alphabetically so the list is deterministic.
    pub fn new(actions: impl IntoIterator<Item = Box<dyn Action>>, cx: &App) -> Self {
        let hidden = hidden_action_names();
        let usage = cx.try_global::<PaletteUsage>();
        let mut entries: Vec<PaletteEntry> = actions
            .into_iter()
            .filter(|action| !hidden.contains(&action.name()))
            .map(|action| PaletteEntry {
                name: humanize_name(action.name()),
                action,
            })
            .collect();
        entries.sort_by(|left, right| {
            // A never-used action's [`NEVER_USED`] recency sorts it behind every use,
            // so the used actions lead, most recent first.
            recency_of(usage, left.action.name())
                .cmp(&recency_of(usage, right.action.name()))
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.action.name().cmp(right.action.name()))
        });
        let matches: Vec<usize> = (0..entries.len()).collect();
        Self {
            match_positions: vec![Vec::new(); matches.len()],
            entries,
            matches,
            selected: 0,
        }
    }

    /// Every entry, in the order the palette lists them.
    pub fn entries(&self) -> &[PaletteEntry] {
        &self.entries
    }

    /// The entry behind match `index` — [`None`] when the row is out of range.
    fn entry_at(&self, index: usize) -> Option<&PaletteEntry> {
        self.matches
            .get(index)
            .and_then(|entry_index| self.entries.get(*entry_index))
    }
}

impl PickerDelegate for PaletteDelegate {
    fn match_count(&self) -> usize {
        self.matches.len()
    }

    fn selected_index(&self) -> usize {
        self.selected
    }

    fn set_selected_index(&mut self, index: usize, cx: &mut Context<Picker<Self>>) {
        self.selected = index;
        cx.notify();
    }

    fn update_matches(&mut self, query: &str, cx: &mut Context<Picker<Self>>) {
        (self.matches, self.match_positions) =
            crate::fuzzy::rank(query, self.entries.iter().map(|entry| entry.name.as_str()))
                .into_iter()
                .map(|string_match| (string_match.candidate_index, string_match.positions))
                .unzip();
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(entry) = self.entry_at(self.selected) else {
            return;
        };
        // Confirming is where the palette learns what the user actually picks: the
        // action leads the next palette's rows (design S15/R15).
        cx.default_global::<PaletteUsage>()
            .record(entry.action.name());
        let action = entry.action.boxed_clone();
        // Dismiss first: the modal layer restores focus as it goes. The dispatch is one
        // effect later (`window.defer`), so it runs against the *restored* focus and the
        // action reaches the handler it would reach without the palette.
        cx.emit(DismissEvent);
        window.defer(cx, move |window, cx| {
            window.dispatch_action(action, cx);
        });
    }

    fn dismissed(&mut self, _window: &mut Window, _cx: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        index: usize,
        _selected: bool,
        _window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let Some(entry) = self.entry_at(index) else {
            return div().into_any_element();
        };
        let positions = self
            .match_positions
            .get(index)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let text_size = TextSize::Default;
        h_flex()
            .w_full()
            .min_w_0()
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(
                div()
                    .id(format!("palette-name-{}", entry.action.name()))
                    .min_w_0()
                    .flex_1()
                    .text_size(text_size.rems(cx))
                    .line_height(text_size.line_height(cx))
                    .truncate()
                    .tooltip(Tooltip::text(entry.name.clone()).builder())
                    .child(
                        StyledText::new(entry.name.clone()).with_highlights(match_highlights(
                            &entry.name,
                            positions,
                            cx,
                        )),
                    ),
            )
            // The whole keymap, not the focused contexts: the query field has focus,
            // and `request::Send`'s Ctrl+Enter must still show.
            .child(KeyBinding::from_keymap(entry.action.as_ref()))
            .into_any_element()
    }

    fn match_key(&self, index: usize) -> ElementId {
        // The action name is the row's identity — never its rank, which the query changes.
        self.entry_at(index)
            .map(|entry| ElementId::from(format!("palette-action-{}", entry.action.name())))
            .unwrap_or_else(|| ElementId::from("palette-row"))
    }

    fn placeholder_text(&self) -> SharedString {
        SharedString::new_static("Type a command")
    }
}

/// The approved fill-in for matched characters (board 24:1224): semibold in
/// `text_accent`, as byte ranges of `name` for [`StyledText`].
fn match_highlights(
    name: &str,
    positions: &[usize],
    cx: &App,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let style = HighlightStyle {
        color: Some(cx.theme().colors().text_accent),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    name.char_indices()
        .enumerate()
        .filter(|(char_index, _)| positions.contains(char_index))
        .map(|(_, (byte_index, character))| (byte_index..byte_index + character.len_utf8(), style))
        .collect()
}

/// The name a row shows for an action: the namespace and the struct name, each split
/// into words and capitalized — `request::SendRequest` → "Request: Send Request".
fn humanize_name(action_name: &str) -> String {
    action_name
        .split("::")
        .map(humanize_segment)
        .collect::<Vec<_>>()
        .join(": ")
}

/// `SendRequest`, `send_request` or `URLBar` → "Send Request", "Send Request", "URL Bar";
/// a [`KNOWN_TERMS`] run keeps its own spelling: `NewGraphQlRequest` → "New GraphQL Request".
fn humanize_segment(segment: &str) -> String {
    let words: Vec<&str> = segment
        .split(['_', ' '])
        .filter(|word| !word.is_empty())
        .flat_map(split_camel_case)
        .collect();
    let mut shown = Vec::with_capacity(words.len());
    let mut rest = words.as_slice();
    while let Some((first, tail)) = rest.split_first() {
        match known_term(rest) {
            Some((length, spelling)) => {
                shown.push(spelling.to_string());
                rest = rest.get(length..).unwrap_or_default();
            }
            None => {
                shown.push(capitalize_word(first));
                rest = tail;
            }
        }
    }
    shown.join(" ")
}

/// Names and acronyms whose spelling camel-case splitting cannot recover: the words an
/// action name splits into (lowercase) and how the product spells them. Multi-word terms
/// come first, so `NewWebSocketRequest` reads "WebSocket", not "Web Socket".
const KNOWN_TERMS: &[(&[&str], &str)] = &[
    (&["graph", "ql"], "GraphQL"),
    (&["web", "socket"], "WebSocket"),
    (&["socket", "io"], "Socket.IO"),
    (&["o", "auth"], "OAuth"),
    (&["grpc"], "gRPC"),
    (&["curl"], "cURL"),
    (&["url"], "URL"),
    (&["tls"], "TLS"),
    (&["json"], "JSON"),
    (&["http"], "HTTP"),
    (&["har"], "HAR"),
    (&["jwt"], "JWT"),
    (&["api"], "API"),
];

/// The [`KNOWN_TERMS`] entry `words` starts with: how many words it spans and its spelling.
fn known_term(words: &[&str]) -> Option<(usize, &'static str)> {
    KNOWN_TERMS.iter().find_map(|(term, spelling)| {
        let matches = term.len() <= words.len()
            && term
                .iter()
                .zip(words)
                .all(|(term_word, word)| word.eq_ignore_ascii_case(term_word));
        matches.then_some((term.len(), *spelling))
    })
}

/// The words a camelCase run is made of: `SendURLBar` → ["Send", "URL", "Bar"]. A word
/// starts at a capital that follows a lowercase or numeric character, or at the capital
/// that opens a lowercase run (`SendURL|Bar`).
fn split_camel_case(segment: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = 0;
    let mut previous: Option<char> = None;
    let mut characters = segment.char_indices().peekable();
    while let Some((index, character)) = characters.next() {
        if index > start {
            let next = characters.peek().map(|(_, character)| *character);
            let opens_word =
                previous.is_some_and(|previous| previous.is_lowercase() || previous.is_numeric());
            let ends_acronym =
                previous.is_some_and(char::is_uppercase) && next.is_some_and(char::is_lowercase);
            if character.is_uppercase() && (opens_word || ends_acronym) {
                words.push(&segment[start..index]);
                start = index;
            }
        }
        previous = Some(character);
    }
    if start < segment.len() {
        words.push(&segment[start..]);
    }
    words
}

/// The word with its first character uppercased: `request` → `Request`.
fn capitalize_word(word: &str) -> String {
    let mut characters = word.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
        None => String::new(),
    }
}

/// The actions the palette hides: the picker's own navigation actions and the toggle
/// that opened it. They are dispatchable from where the user is, but listing them would
/// offer the palette to itself.
fn hidden_action_names() -> [&'static str; 5] {
    [
        picker::SelectNext::name_for_type(),
        picker::SelectPrevious::name_for_type(),
        picker::Confirm::name_for_type(),
        picker::Cancel::name_for_type(),
        palette::Toggle::name_for_type(),
    ]
}

/// Wire the palette to `palette::Toggle` (PRD REQ-UI-05): open it over the active
/// workspace — or close it, [`Workspace::toggle_modal`] toggles — listing what the user
/// can dispatch where they are.
pub fn init(cx: &mut App) {
    cx.on_action(toggle_palette);
}

/// Open the palette in the active window. `palette::Toggle` reaches this through GPUI's
/// app-level action listeners: the dispatch happens inside the window's own update and a
/// window cannot be updated while it is on the update stack, so the toggle is deferred —
/// the shape Zed's `with_active_or_new_workspace` uses for the same situation.
fn toggle_palette(_: &palette::Toggle, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    cx.defer(move |cx| {
        match window_handle.update(cx, |root, window, cx| {
            let Ok(workspace) = root.downcast::<Workspace>() else {
                return;
            };
            // Collected before the palette takes focus: the list is what the user
            // could dispatch where they were, not what the query field can.
            let actions = window.available_actions(cx);
            workspace.update(cx, |workspace, cx| {
                workspace.toggle_modal(window, cx, |window, cx| {
                    Picker::new(PaletteDelegate::new(actions, cx), window, cx)
                });
            });
        }) {
            Ok(()) => {}
            // The window closed between the keystroke and this callback: there is no
            // workspace left to open the palette over and nobody left to tell, so this
            // toggle is dropped here on purpose — the discard is spelled out, not a
            // result silently dropped on the floor.
            Err(_window_gone) => {}
        }
    });
}

/// A picker is a modal: it renders, takes focus and says when it is done by emitting
/// [`DismissEvent`] — the [`ModalView`] contract of `crates/workspace/src/modal_layer.rs`.
///
/// Every picker drops from the title bar instead of centring: its top sits 56 px below
/// the window's (boards 23:4205, 24:445 and the other `Picker/…` frames), so the list
/// grows downward under a query field that never moves.
impl<D: PickerDelegate> ModalView for Picker<D> {
    fn placement(&self) -> ModalPlacement {
        ModalPlacement::Top(PICKER_TOP_PX)
    }
}

/// How far below the window's top edge a picker's top sits.
pub const PICKER_TOP_PX: f32 = 56.;

#[cfg(test)]
#[path = "palette_window_tests.rs"]
mod window_tests;

#[cfg(test)]
#[path = "palette_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "palette_recent_tests.rs"]
mod recent_tests;

#[cfg(test)]
#[path = "palette_acronym_tests.rs"]
mod acronym_tests;

#[cfg(test)]
#[path = "palette_highlight_tests.rs"]
mod highlight_tests;
