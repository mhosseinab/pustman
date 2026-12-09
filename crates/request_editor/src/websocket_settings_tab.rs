//! The WebSocket editor's Settings tab (board "SPEC · WebSocket · Settings tab"):
//! the three [`WebSocketSettings`] — handshake timeout, reconnect attempts, max message
//! size — each in one field.
//!
//! - An empty field inherits; its placeholder names what it inherits.
//! - A field saves on Enter or when it loses focus. Text that is not a valid value shows
//!   an inline error under the field and is not saved: the last valid value stays.
//! - Escape reverts the field to the saved value. "Reset to defaults" clears all three.
//!
//! `Decision:` the module hangs under `websocket_editor` (declared there with `#[path]`)
//! rather than the crate root, because the crate root is outside this module.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, Focusable, IntoElement, ParentElement, Render,
    SharedString, Subscription, Window,
};
use http_engine::SendSettings;
use pustman_actions::request::Cancel;
use text_input::{TextInput, TextInputEvent};
use ui::components::form_field::FormField;
use ui::prelude::*;
use websocket_client::connection_settings::WebSocketSettings;

/// The box's width in pixels at the default scale: every Settings control is 200 px.
const FIELD_BOX_WIDTH_PX: f32 = 200.;

/// The field column's width in pixels: the box, then the unit beside it.
const FIELD_COLUMN_WIDTH_PX: f32 = FIELD_BOX_WIDTH_PX + UNIT_WIDTH_PX;

/// The unit label's slot beside each box, sized for the longest unit ("attempts").
pub(crate) const UNIT_WIDTH_PX: f32 = 64.;

/// The inline error under a handshake timeout or max message size that is not valid.
const POSITIVE_ERROR: &str = "Must be a whole number greater than 0, or empty for no limit.";

/// The longest handshake timeout the field accepts: ten minutes.
const MAX_HANDSHAKE_TIMEOUT_MS: u64 = 600_000;

/// The most reconnect attempts the field accepts.
const MAX_RECONNECT_ATTEMPTS: u32 = 100;

const HANDSHAKE_TIMEOUT_TOO_LONG: &str = "Must be at most 600000 ms (10 minutes).";
const RECONNECT_ATTEMPTS_ERROR: &str = "Must be a whole number from 0 to 100.";

/// Test hook: the "Reset to defaults" button.
pub const RESET_SELECTOR: &str = "websocket-settings-reset";

/// One of the tab's three fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingField {
    HandshakeTimeout,
    ReconnectAttempts,
    MaxMessageSize,
}

impl SettingField {
    pub const ALL: [SettingField; 3] = [
        SettingField::HandshakeTimeout,
        SettingField::ReconnectAttempts,
        SettingField::MaxMessageSize,
    ];

    fn index(self) -> usize {
        match self {
            SettingField::HandshakeTimeout => 0,
            SettingField::ReconnectAttempts => 1,
            SettingField::MaxMessageSize => 2,
        }
    }

    /// The stable key the field's element IDs and test selectors derive from.
    pub fn key(self) -> &'static str {
        match self {
            SettingField::HandshakeTimeout => "websocket-settings-handshake-timeout",
            SettingField::ReconnectAttempts => "websocket-settings-reconnect-attempts",
            SettingField::MaxMessageSize => "websocket-settings-max-message-size",
        }
    }

    fn name(self) -> &'static str {
        match self {
            SettingField::HandshakeTimeout => "Handshake timeout",
            SettingField::ReconnectAttempts => "Reconnect attempts",
            SettingField::MaxMessageSize => "Max message size",
        }
    }

    fn description(self) -> &'static str {
        match self {
            SettingField::HandshakeTimeout => {
                "Time to wait for the server to accept the upgrade. Empty uses the request timeout."
            }
            SettingField::ReconnectAttempts => {
                "Times a dropped connection is re-dialled. 0 never reconnects."
            }
            SettingField::MaxMessageSize => {
                "Largest received message. Larger messages close the connection (1009)."
            }
        }
    }

    fn unit(self) -> &'static str {
        match self {
            SettingField::HandshakeTimeout => "ms",
            SettingField::ReconnectAttempts => "attempts",
            SettingField::MaxMessageSize => "bytes",
        }
    }

    /// What an empty field inherits, as its placeholder says it.
    pub fn placeholder(self) -> String {
        match self {
            SettingField::HandshakeTimeout => {
                format!("Inherit ({})", SendSettings::default().timeout.as_millis())
            }
            SettingField::ReconnectAttempts => String::from("0"),
            SettingField::MaxMessageSize => String::from("No limit"),
        }
    }

    /// The field's text for `settings`: empty where the value is the inherited one.
    fn text(self, settings: &WebSocketSettings) -> String {
        match self {
            SettingField::HandshakeTimeout => settings
                .handshake_timeout
                .map(|timeout| timeout.as_millis().to_string())
                .unwrap_or_default(),
            SettingField::ReconnectAttempts => match settings.reconnect_attempts {
                0 => String::new(),
                attempts => attempts.to_string(),
            },
            SettingField::MaxMessageSize => settings
                .max_message_size
                .map(|size| size.to_string())
                .unwrap_or_default(),
        }
    }

    /// `settings` with this field set from `text`, or the inline error saying why `text`
    /// is not a value.
    fn parse_into(
        self,
        text: &str,
        settings: WebSocketSettings,
    ) -> Result<WebSocketSettings, &'static str> {
        let text = text.trim();
        let mut next = settings;
        match self {
            SettingField::HandshakeTimeout => {
                let timeout = positive(text)?;
                if timeout.is_some_and(|millis| millis > MAX_HANDSHAKE_TIMEOUT_MS) {
                    return Err(HANDSHAKE_TIMEOUT_TOO_LONG);
                }
                next.handshake_timeout = timeout.map(Duration::from_millis);
            }
            SettingField::ReconnectAttempts => {
                next.reconnect_attempts = if text.is_empty() {
                    0
                } else {
                    digits(text)
                        .and_then(|text| text.parse::<u32>().ok())
                        .filter(|attempts| *attempts <= MAX_RECONNECT_ATTEMPTS)
                        .ok_or(RECONNECT_ATTEMPTS_ERROR)?
                };
            }
            SettingField::MaxMessageSize => next.max_message_size = positive(text)?,
        }
        Ok(next)
    }
}

/// Empty is `None`; anything else must be a whole number above 0.
fn positive(text: &str) -> Result<Option<u64>, &'static str> {
    if text.is_empty() {
        return Ok(None);
    }
    match digits(text).map(str::parse::<u64>) {
        Some(Ok(value)) if value > 0 => Ok(Some(value)),
        _ => Err(POSITIVE_ERROR),
    }
}

/// `text` if it is only ASCII digits: `parse` alone would take a leading `+`.
fn digits(text: &str) -> Option<&str> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())).then_some(text)
}

/// What the tab tells its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebSocketSettingsTabEvent {
    /// The settings changed to these; the owner saves them into the request.
    Changed(WebSocketSettings),
}

/// The Settings tab of a WebSocket request.
pub struct WebSocketSettingsTab {
    settings: WebSocketSettings,
    inputs: [Entity<TextInput>; 3],
    errors: [Option<&'static str>; 3],
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<WebSocketSettingsTabEvent> for WebSocketSettingsTab {}

impl WebSocketSettingsTab {
    pub fn new(settings: WebSocketSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inputs = SettingField::ALL.map(|field| {
            let input = cx.new(|cx| {
                TextInput::new(window, cx)
                    .with_placeholder(SharedString::from(field.placeholder()))
                    .without_focus_ring()
            });
            input.read(cx).focus_handle(cx).tab_stop(true);
            input.update(cx, |input, cx| input.set_text(&field.text(&settings), cx));
            input
        });
        let mut subscriptions = Vec::new();
        for field in SettingField::ALL {
            let Some(input) = inputs.get(field.index()) else {
                continue;
            };
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |tab, _input, event, _window, cx| {
                    if *event == TextInputEvent::Submitted {
                        tab.commit(field, cx);
                    }
                },
            ));
            let focus = input.read(cx).focus_handle(cx);
            subscriptions.push(cx.on_blur(&focus, window, move |tab, _window, cx| {
                tab.commit(field, cx);
            }));
        }
        Self {
            settings,
            inputs,
            errors: [None; 3],
            _subscriptions: subscriptions,
        }
    }

    pub fn settings(&self) -> WebSocketSettings {
        self.settings
    }

    pub fn input(&self, field: SettingField) -> Option<&Entity<TextInput>> {
        self.inputs.get(field.index())
    }

    /// The inline error under `field`, if its text is not a value.
    pub fn error(&self, field: SettingField) -> Option<&'static str> {
        self.errors.get(field.index()).copied().flatten()
    }

    /// Save `field`'s text, or show why it cannot be saved.
    pub fn commit(&mut self, field: SettingField, cx: &mut Context<Self>) {
        let Some(text) = self.input(field).map(|input| input.read(cx).text()) else {
            return;
        };
        let result = field.parse_into(&text, self.settings);
        if let Some(error) = self.errors.get_mut(field.index()) {
            *error = result.err();
        }
        if let Ok(next) = result {
            let canonical = field.text(&next);
            if canonical != text
                && let Some(input) = self.input(field)
            {
                input.update(cx, |input, cx| input.set_text(&canonical, cx));
            }
            if next != self.settings {
                self.settings = next;
                cx.emit(WebSocketSettingsTabEvent::Changed(next));
            }
        }
        cx.notify();
    }

    /// Save every field's text, as a blur would.
    pub fn commit_all(&mut self, cx: &mut Context<Self>) {
        for field in SettingField::ALL {
            self.commit(field, cx);
        }
    }

    /// Whether Escape on `field` has anything to undo.
    fn has_revert(&self, field: SettingField, cx: &gpui::App) -> bool {
        self.error(field).is_some()
            || self
                .input(field)
                .is_some_and(|input| input.read(cx).text() != field.text(&self.settings))
    }

    /// Put `field` back to the saved value and drop its error.
    pub fn revert(&mut self, field: SettingField, cx: &mut Context<Self>) {
        let text = field.text(&self.settings);
        if let Some(input) = self.input(field) {
            input.update(cx, |input, cx| input.set_text(&text, cx));
        }
        if let Some(error) = self.errors.get_mut(field.index()) {
            *error = None;
        }
        cx.notify();
    }

    /// Clear all three back to inherit.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let changed = self.settings != WebSocketSettings::default();
        self.settings = WebSocketSettings::default();
        for field in SettingField::ALL {
            self.revert(field, cx);
        }
        if changed {
            cx.emit(WebSocketSettingsTabEvent::Changed(self.settings));
        }
    }

    fn render_row(&self, field: SettingField, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.input(field)?.clone();
        let focus = input.read(cx).focus_handle(cx);
        let mut form_field = FormField::new(field.key(), field.name())
            .without_caption()
            .focus_handle(focus)
            .content(input)
            // A fixed unit slot keeps all three boxes 200 px, whatever the unit's
            // length.
            .trailing(
                div().flex_none().w(px_to_rems(UNIT_WIDTH_PX)).child(
                    Label::new(SharedString::new_static(field.unit()))
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                ),
            );
        if let Some(error) = self.error(field) {
            form_field = form_field.error(SharedString::new_static(error));
        }
        Some(setting_row(
            SharedString::new_static(field.name()),
            SharedString::new_static(field.description()),
            div()
                .flex_none()
                .w(px_to_rems(FIELD_COLUMN_WIDTH_PX))
                // Escape in an edited field reverts it and stops there; with
                // nothing to revert it reaches the editor's Cancel (a connect).
                .on_action(cx.listener(move |tab, _: &Cancel, _window, cx| {
                    if tab.has_revert(field, cx) {
                        tab.revert(field, cx);
                    } else {
                        cx.propagate();
                    }
                }))
                .child(form_field)
                .into_any_element(),
            cx,
        ))
    }
}

/// One Settings row across the tab's whole width: the name and its help on the left,
/// the control at the right edge, a divider under it (Figma WebSocket Settings). The
/// editor's Closing rows use it too.
pub(crate) fn setting_row(
    name: SharedString,
    description: SharedString,
    control: AnyElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(DynamicSpacing::Base12.rems(cx))
        .py(DynamicSpacing::Base06.rems(cx))
        .border_b_1()
        .border_color(cx.theme().colors().border_variant)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(DynamicSpacing::Base01.rems(cx))
                .child(Label::new(name).truncate())
                .child(
                    Label::new(description)
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                ),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// A Settings group's title ("Connection", "Closing").
pub(crate) fn setting_group(title: &'static str, cx: &App) -> Div {
    div().pt(DynamicSpacing::Base08.rems(cx)).child(
        div()
            .debug_selector(move || setting_group_selector(title))
            .child(
                Label::new(SharedString::new_static(title))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            ),
    )
}

/// Test hook: a Settings group's title.
pub fn setting_group_selector(title: &str) -> String {
    format!("websocket-settings-group-{title}")
}

/// `field` laid out as the numeric rows lay out theirs: the box, the `FormField` gap,
/// then an empty unit slot, in the same column width — so a box the editor adds beside
/// these (the Closing rows) lines up with theirs on both edges.
pub(crate) fn unit_column(field: AnyElement, cx: &App) -> AnyElement {
    h_flex()
        .flex_none()
        .w(px_to_rems(FIELD_COLUMN_WIDTH_PX))
        // `FormField`'s gap between its box and its trailing slot.
        .gap(DynamicSpacing::Base06.rems(cx))
        .child(div().flex_1().min_w_0().child(field))
        .child(div().flex_none().w(px_to_rems(UNIT_WIDTH_PX)))
        .into_any_element()
}

impl Render for WebSocketSettingsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_w_0()
            .children(
                SettingField::ALL
                    .into_iter()
                    .filter_map(|field| self.render_row(field, cx)),
            )
            .child(
                div().debug_selector(|| RESET_SELECTOR.to_string()).child(
                    Button::new(
                        RESET_SELECTOR,
                        SharedString::new_static("Reset to defaults"),
                    )
                    .style(ButtonStyle::Transparent)
                    .label_color(Color::Accent)
                    .on_click(cx.listener(|tab, _event, _window, cx| tab.reset(cx))),
                ),
            )
    }
}

#[cfg(test)]
#[path = "websocket_settings_tab_tests.rs"]
mod tests;
