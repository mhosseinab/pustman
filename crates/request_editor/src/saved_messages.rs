//! Saved messages of a WebSocket request (PRD REQ-WS-03): a composed message saved by
//! name inside the request (`WebSocketRequest.saved_messages`, written by the tab's
//! save), resent with one click or from the keyboard, renamed and deleted.
//!
//! The list is one focus stop: Up and Down move the selection, Enter sends the selected
//! message, F2 renames it and Delete removes it; Escape asks the editor to close the
//! popover it floats in. A click loads a message into the composer, a double click sends
//! it. The name field (the composer's Save popover) saves the composer's text on Enter.
//! The [`SavedMessages`] view owns the
//! list; the WebSocket editor owns the composer and the session, so the view asks it to
//! save or send through [`SavedMessagesEvent`] and reports every change with
//! [`SavedMessagesEvent::Changed`].
//!
//! `Decision:` names are the key of a saved message: saving under a name that exists
//! replaces that message (it updates it in place), and a rename onto another message's
//! name is refused inline. Row element IDs come from the names, so they stay stable when
//! the list reorders.
//!
//! `Decision:` a binary message keeps its encoding (`base64` or `hex`) in the saved
//! message's `encoding` key, the key the workspace format already carries for it, so it
//! reopens in the composer mode it was saved from.

use api_model::{MessageKind, SavedMessage};
use gpui::{
    Entity, EventEmitter, Focusable, KeyDownEvent, ScrollStrategy, Subscription,
    UniformListScrollHandle, uniform_list,
};
use text_input::{TextInput, TextInputEvent};
use ui::prelude::*;

use crate::websocket_editor::ComposerKind;

/// The debug selector of the saved-message list.
pub const SAVED_MESSAGES_SELECTOR: &str = "websocket-saved-messages";

/// The key of a binary message's encoding in a saved message.
const ENCODING_KEY: &str = "encoding";

/// The height of one row of the list, and how many rows show before it scrolls.
const ROW_HEIGHT_PX: f32 = 48.;
const VISIBLE_ROWS: f32 = 6.;

/// What the list asks of the editor that mounts it.
#[derive(Clone, Debug, PartialEq)]
pub enum SavedMessagesEvent {
    /// Save the composer's current message under `name`.
    SaveComposed { name: String },
    /// Send this saved message on the open session.
    Send(SavedMessage),
    /// The list changed: a save, rename or delete. Holds the whole list.
    Changed(Vec<SavedMessage>),
    /// Put this saved message in the composer.
    Load(SavedMessage),
    /// Escape on the list: close the popover it floats in.
    Dismissed,
}

/// A saved message made of the composer's `kind` and `text`.
pub fn saved_message(name: &str, kind: ComposerKind, text: String) -> SavedMessage {
    let (kind, encoding) = match kind {
        ComposerKind::Text => (MessageKind::Text, None),
        ComposerKind::Json => (MessageKind::Json, None),
        ComposerKind::Base64 => (MessageKind::Binary, Some("base64")),
        ComposerKind::Hex => (MessageKind::Binary, Some("hex")),
    };
    let mut extra = std::collections::BTreeMap::new();
    if let Some(encoding) = encoding {
        extra.insert(
            ENCODING_KEY.to_string(),
            serde_json::Value::String(encoding.to_string()),
        );
    }
    SavedMessage {
        name: name.to_string(),
        kind,
        payload: text,
        extra,
    }
}

/// The composer mode a saved message is sent and reopened in.
pub fn composer_kind(message: &SavedMessage) -> ComposerKind {
    match message.kind {
        MessageKind::Text => ComposerKind::Text,
        MessageKind::Json => ComposerKind::Json,
        MessageKind::Binary => {
            let hex = message
                .extra
                .get(ENCODING_KEY)
                .and_then(|encoding| encoding.as_str())
                == Some("hex");
            if hex {
                ComposerKind::Hex
            } else {
                ComposerKind::Base64
            }
        }
    }
}

/// The saved-message list of one WebSocket request.
pub struct SavedMessages {
    focus_handle: FocusHandle,
    messages: Vec<SavedMessage>,
    selected: Option<usize>,
    name_input: Entity<TextInput>,
    rename_input: Entity<TextInput>,
    /// The message being renamed, by index.
    renaming: Option<usize>,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SavedMessagesEvent> for SavedMessages {}

impl SavedMessages {
    pub fn new(messages: Vec<SavedMessage>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder(SharedString::new_static("Message name"))
                // The Save popover's frame is its one box and focus ring.
                .without_horizontal_padding()
                .without_focus_ring()
        });
        name_input.read(cx).focus_handle(cx).tab_stop(true);
        let rename_input = cx.new(|cx| {
            TextInput::new(window, cx).with_placeholder(SharedString::new_static("New name"))
        });
        let subscriptions = vec![
            cx.subscribe_in(&name_input, window, Self::on_name_event),
            cx.subscribe_in(&rename_input, window, Self::on_rename_event),
        ];
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            selected: (!messages.is_empty()).then_some(0),
            messages,
            name_input,
            rename_input,
            renaming: None,
            error: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn messages(&self) -> &[SavedMessage] {
        &self.messages
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn name_input(&self) -> &Entity<TextInput> {
        &self.name_input
    }

    pub fn rename_input(&self) -> &Entity<TextInput> {
        &self.rename_input
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Ask the editor to save the composer under the name field's text.
    pub fn request_save(&mut self, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.error = Some("Name the message to save it.".to_string());
            cx.notify();
            return;
        }
        self.error = None;
        cx.emit(SavedMessagesEvent::SaveComposed { name });
        cx.notify();
    }

    /// Add `message`, or replace the saved message of the same name, and select it.
    pub fn save(&mut self, message: SavedMessage, cx: &mut Context<Self>) {
        let index = match self
            .messages
            .iter()
            .position(|each| each.name == message.name)
        {
            Some(index) => {
                if let Some(slot) = self.messages.get_mut(index) {
                    *slot = message;
                }
                index
            }
            None => {
                self.messages.push(message);
                self.messages.len() - 1
            }
        };
        self.name_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.select(index, cx);
        self.changed(cx);
    }

    pub fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.messages.len() {
            self.selected = Some(index);
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn select_by(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(last) = self.messages.len().checked_sub(1) else {
            return;
        };
        let next = match self.selected {
            Some(current) => current.saturating_add_signed(step).min(last),
            None => 0,
        };
        self.select(next, cx);
    }

    /// Send the message at `index`.
    pub fn send(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(message) = self.messages.get(index).cloned() {
            self.selected = Some(index);
            cx.emit(SavedMessagesEvent::Send(message));
            cx.notify();
        }
    }

    /// Load the message at `index` into the composer.
    pub fn load(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(message) = self.messages.get(index).cloned() {
            self.selected = Some(index);
            cx.emit(SavedMessagesEvent::Load(message));
            cx.notify();
        }
    }

    /// Forget a failed save's message, as the name popover closes.
    pub fn clear_error(&mut self, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
        }
    }

    pub fn delete(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.messages.len() {
            return;
        }
        self.messages.remove(index);
        self.renaming = None;
        self.selected = match self.messages.len() {
            0 => None,
            len => Some(index.min(len - 1)),
        };
        self.changed(cx);
    }

    /// Open the rename field on the message at `index`.
    pub fn start_rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self.messages.get(index) else {
            return;
        };
        let name = message.name.clone();
        self.renaming = Some(index);
        self.selected = Some(index);
        self.rename_input
            .update(cx, |input, cx| input.set_text(&name, cx));
        window.focus(&self.rename_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Rename the message being renamed to the rename field's text.
    pub fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.renaming else {
            return;
        };
        let name = self.rename_input.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.error = Some("A saved message needs a name.".to_string());
            cx.notify();
            return;
        }
        let taken = self
            .messages
            .iter()
            .enumerate()
            .any(|(other, message)| other != index && message.name == name);
        if taken {
            self.error = Some(format!("A saved message is already named “{name}”."));
            cx.notify();
            return;
        }
        if let Some(message) = self.messages.get_mut(index) {
            message.name = name;
        }
        self.renaming = None;
        self.error = None;
        window.focus(&self.focus_handle, cx);
        self.changed(cx);
    }

    /// The popover closed: an open rename and its error don't outlive it.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() | self.error.take().is_some() {
            cx.notify();
        }
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = None;
        self.error = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(SavedMessagesEvent::Changed(self.messages.clone()));
        cx.notify();
    }

    fn on_name_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event == TextInputEvent::Submitted {
            self.request_save(cx);
        }
    }

    fn on_rename_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event == TextInputEvent::Submitted {
            self.commit_rename(window, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            if event.keystroke.key == "escape" {
                self.cancel_rename(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if !self.focus_handle.is_focused(window) {
            return;
        }
        if event.keystroke.key == "escape" {
            cx.emit(SavedMessagesEvent::Dismissed);
            cx.stop_propagation();
            return;
        }
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.select_by(-1, cx),
            "down" => self.select_by(1, cx),
            "enter" => {
                if let Some(index) = self.selected {
                    self.send(index, cx);
                }
            }
            "f2" => {
                if let Some(index) = self.selected {
                    self.start_rename(index, window, cx);
                }
            }
            "delete" => {
                if let Some(index) = self.selected {
                    self.delete(index, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(message) = self.messages.get(index) else {
            return div().into_any_element();
        };
        let selected = self.selected == Some(index);
        let id = |part: &str| SharedString::from(format!("saved-message-{part}-{}", message.name));
        let colors = cx.theme().colors();
        let name: AnyElement = if self.renaming == Some(index) {
            div()
                .flex_1()
                .min_w_0()
                .border_1()
                .border_color(colors.border_focused)
                .rounded_sm()
                .child(self.rename_input.clone())
                .into_any_element()
        } else {
            let preview = message
                .payload
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
            // Two lines (Figma 106:3138): the name with its format chip at the right,
            // then a mono preview of the body.
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(DynamicSpacing::Base01.rems(cx))
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(DynamicSpacing::Base06.rems(cx))
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(SharedString::from(message.name.clone()))
                                    .size(LabelSize::Small)
                                    .truncate(),
                            ),
                        )
                        .child(Badge::new(SharedString::new_static(format_badge(
                            composer_kind(message),
                        )))),
                )
                .child(
                    div().min_w_0().overflow_hidden().font_buffer(cx).child(
                        Label::new(SharedString::from(preview))
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .truncate(),
                    ),
                )
                .into_any_element()
        };
        h_flex()
            .id(ElementId::Name(id("row")))
            .h(px_to_rems(ROW_HEIGHT_PX))
            .w_full()
            .px(DynamicSpacing::Base06.rems(cx))
            .gap(DynamicSpacing::Base04.rems(cx))
            .items_center()
            .cursor_pointer()
            .rounded_sm()
            // Selection is the element_selected fill, never an outline (Figma 106:3138).
            .when(selected, |row| row.bg(colors.element_selected))
            .hover(|row| row.bg(colors.element_hover))
            .aria_label(SharedString::from(format!(
                "{}, {}. Click to load, double-click to send",
                message.name,
                composer_kind(message).label()
            )))
            .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                if event.click_count() >= 2 {
                    this.send(index, cx);
                } else {
                    this.load(index, cx);
                }
            }))
            .child(name)
            .child(
                IconButton::new(
                    ElementId::Name(id("send")),
                    IconName::Send,
                    Tooltip::text("Send this saved message (Enter)"),
                )
                .on_click(cx.listener(move |this, _event, _window, cx| this.send(index, cx))),
            )
            .child(
                IconButton::new(
                    ElementId::Name(id("rename")),
                    IconName::Pencil,
                    Tooltip::text("Rename this saved message (F2)"),
                )
                .on_click(
                    cx.listener(move |this, _event, window, cx| {
                        this.start_rename(index, window, cx)
                    }),
                ),
            )
            .child(
                IconButton::new(
                    ElementId::Name(id("delete")),
                    IconName::Trash,
                    Tooltip::text("Delete this saved message (Delete)"),
                )
                .on_click(cx.listener(move |this, _event, _window, cx| this.delete(index, cx))),
            )
            .into_any_element()
    }
}

impl Focusable for SavedMessages {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SavedMessages {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.messages.len();
        let list: AnyElement = if count == 0 {
            Label::new(SharedString::new_static(
                "No saved messages. Save the composed message to resend it later.",
            ))
            .size(LabelSize::Small)
            .color(Color::Muted)
            .into_any_element()
        } else {
            let rows = VISIBLE_ROWS.min(count as f32);
            uniform_list(
                "websocket-saved-message-list",
                count,
                cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                    range
                        .map(|index| this.render_row(index, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .h(px_to_rems(ROW_HEIGHT_PX * rows))
            .w_full()
            .into_any_element()
        };
        v_flex()
            .id("websocket-saved-messages")
            .debug_selector(|| SAVED_MESSAGES_SELECTOR.to_owned())
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .w_full()
            .gap(DynamicSpacing::Base04.rems(cx))
            .child(
                h_flex()
                    .justify_between()
                    .px(DynamicSpacing::Base06.rems(cx))
                    .child(
                        Label::new(SharedString::from(format!("Saved messages · {count}")))
                            .size(LabelSize::Small),
                    )
                    .child(
                        Icon::new(IconName::Search)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .when_some(self.error.clone(), |list, error| {
                list.child(
                    Label::new(SharedString::from(error))
                        .size(LabelSize::Small)
                        .color(Color::Error),
                )
            })
            .child(list)
            .child(
                div()
                    .px(DynamicSpacing::Base06.rems(cx))
                    .pt(DynamicSpacing::Base04.rems(cx))
                    .border_t_1()
                    .border_color(cx.theme().colors().border_variant)
                    .child(
                        Label::new(SharedString::new_static(
                            "Click to load · Double-click to send",
                        ))
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                    ),
            )
    }
}

/// The short format a saved row's badge names.
fn format_badge(kind: ComposerKind) -> &'static str {
    match kind {
        ComposerKind::Text => "TEXT",
        ComposerKind::Json => "JSON",
        ComposerKind::Base64 => "BASE64",
        ComposerKind::Hex => "HEX",
    }
}

#[cfg(test)]
#[path = "saved_messages_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "saved_messages_dismiss_tests.rs"]
mod dismiss_tests;
