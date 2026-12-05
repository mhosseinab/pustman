//! The keybinding hint shown in tooltips, menus and empty states.
//!
//! A hint is read from the active keymap at render time, so it cannot go stale when the
//! user rebinds a key (`references/interaction-focus-a11y.md`: "bindings are shown in
//! tooltips and menus").

use gpui::{
    Action, App, FontWeight, IntoElement, Keystroke, Modifiers, OperatingSystem, ParentElement,
    RenderOnce, SharedString, Styled, Window, div,
};
use theme::ActiveTheme;

use crate::color::Color;
use crate::h_flex;
use crate::spacing::DynamicSpacing;
use crate::typography::{StyledTypography, TextSize};

/// The keys that run an action, as the current keymap spells them on this platform.
#[derive(IntoElement)]
pub struct KeyBinding {
    action: Box<dyn Action>,
    color: Color,
    size: TextSize,
    /// Look the binding up in the whole keymap rather than under the focused element's
    /// key contexts ([`KeyBinding::from_keymap`]).
    from_keymap: bool,
}

impl Clone for KeyBinding {
    fn clone(&self) -> Self {
        Self {
            action: self.action.boxed_clone(),
            color: self.color,
            size: self.size,
            from_keymap: self.from_keymap,
        }
    }
}

impl std::fmt::Debug for KeyBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyBinding")
            .field("action", &self.action.name())
            .finish()
    }
}

impl KeyBinding {
    /// The binding the active keymap has for `action` on this platform.
    pub fn for_action(action: &dyn Action) -> Self {
        Self {
            action: action.boxed_clone(),
            color: Color::Muted,
            size: TextSize::XSmall,
            from_keymap: false,
        }
    }

    /// The binding the whole keymap has for `action`, whatever has focus — for a hint
    /// that must not go blank while focus sits somewhere the action's context does not
    /// reach (an open application menu): an empty state's shortcut chips. The lookup is
    /// [`keymap_binding_text`]'s.
    pub fn from_keymap(action: &dyn Action) -> Self {
        Self {
            from_keymap: true,
            ..Self::for_action(action)
        }
    }

    /// Draw the keys this big. The default is the design system's hint size; an empty
    /// state's chips read at body size instead, where nothing else competes with them.
    pub fn size(mut self, size: TextSize) -> Self {
        self.size = size;
        self
    }

    /// Tint the hint (use [`Color::Disabled`] in a disabled control).
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// The keys as the user would press them: `["Ctrl+Enter"]`, one entry per chord step.
    /// Empty when nothing is bound.
    pub fn keystrokes(&self, window: &Window, cx: &App) -> Vec<String> {
        self.keycaps(window, cx)
            .into_iter()
            .map(|caps| caps.join("+"))
            .collect()
    }

    /// The same keys as one line: `"Ctrl+K Ctrl+S"` for a chord.
    pub fn keystroke_text(&self, window: &Window, cx: &App) -> Option<String> {
        let keys = self.keystrokes(window, cx);
        if keys.is_empty() {
            None
        } else {
            Some(keys.join(" "))
        }
    }
}

/// The keys the keymap binds `action` to, whatever has focus — what an application
/// menu shows beside an entry. A menu is opened from anywhere, so the binding is looked
/// up in the whole keymap rather than under the focused element's key contexts (which is
/// what [`KeyBinding`] does): `request::Send`'s `Ctrl+Enter` shows even while the focus
/// is in the sidebar. The binding added last wins, as GPUI's own keymap docs order it
/// for display. [`None`] when nothing binds the action.
pub fn keymap_binding_text(action: &dyn Action, cx: &App) -> Option<SharedString> {
    let keys = keymap_keycaps(action, cx);
    if keys.is_empty() {
        return None;
    }
    let steps: Vec<String> = keys.into_iter().map(|caps| caps.join("+")).collect();
    Some(SharedString::from(steps.join(" ")))
}

/// The keycaps of the keymap's last binding for `action`, one entry per chord step;
/// empty when nothing binds it.
fn keymap_keycaps(action: &dyn Action, cx: &App) -> Vec<Vec<String>> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    match keymap.bindings_for_action(action).next_back() {
        Some(binding) => binding_caps(binding, cx),
        None => Vec::new(),
    }
}

/// `binding`'s keystrokes as keycaps, one inner entry per key.
fn binding_caps(binding: &gpui::KeyBinding, cx: &App) -> Vec<Vec<String>> {
    let os = cx.platform_info().os;
    binding
        .keystrokes()
        .iter()
        .map(|keystroke| keystroke_keycaps(keystroke.modifiers(), keystroke.key(), os))
        .collect()
}

/// One keystroke as a hint spells it: `Ctrl+Shift+Tab` on Linux and Windows, GPUI's native
/// symbols (`⌘⇧P`) on macOS. GPUI's own display on Linux is the keymap syntax
/// (`ctrl-shift-tab`), which reads as code, not as a key to press.
pub fn keystroke_label(modifiers: &Modifiers, key: &str, os: OperatingSystem) -> String {
    keystroke_keycaps(modifiers, key, os).join("+")
}

/// One keystroke as the keys a hint draws as separate caps: `["Ctrl", "Shift", "Tab"]` on
/// Linux and Windows. macOS spells the whole keystroke in GPUI's native symbols (`⌘⇧P`),
/// one cap.
pub fn keystroke_keycaps(modifiers: &Modifiers, key: &str, os: OperatingSystem) -> Vec<String> {
    if os == OperatingSystem::Mac {
        let keystroke = Keystroke {
            modifiers: *modifiers,
            key: key.to_string(),
            key_char: None,
        };
        return vec![keystroke.display(os).to_string()];
    }
    let platform = if os == OperatingSystem::Windows {
        "Win"
    } else {
        "Super"
    };
    let names = [
        (modifiers.function, "Fn"),
        (modifiers.control, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.platform, platform),
        (modifiers.shift, "Shift"),
    ];
    let mut keys: Vec<String> = names
        .into_iter()
        .filter(|(held, _)| *held)
        .map(|(_, name)| name.to_string())
        .collect();
    keys.push(key_name(key));
    keys
}

fn key_name(key: &str) -> String {
    match key {
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        _ => {
            let mut chars = key.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
    }
}

/// What a drawn keycap reads: Figma's keycaps abbreviate Escape to "Esc" (board 24:677).
/// Only the cap is short — [`keystroke_label`], the accessible label, keeps "Escape".
pub fn keycap_text(key: String) -> String {
    if key == "Escape" {
        "Esc".to_string()
    } else {
        key
    }
}

impl RenderOnce for KeyBinding {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let steps = self.keycaps(window, cx);
        h_flex()
            .font_ui(cx)
            .gap(DynamicSpacing::Base04.rems(cx))
            .children(steps.into_iter().map(|caps| {
                // Figma KeyBinding (9:495): one Keycap per key, 1 px apart.
                h_flex()
                    .gap(DynamicSpacing::Base01.rems(cx))
                    .children(caps.into_iter().map(|key| self.render_keycap(key, cx)))
            }))
    }
}

impl KeyBinding {
    /// Figma Keycap (6:216): 4 px side padding, 1 px `border_variant` border, radius 2,
    /// `Text/XSmall` (10/14 Medium) in `text_muted` — 16 px tall at the hint size.
    fn render_keycap(&self, key: String, cx: &App) -> impl IntoElement {
        div()
            .flex_none()
            .px(DynamicSpacing::Base04.rems(cx))
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().colors().border_variant)
            .text_color(self.color.color(cx))
            .text_ui_size(self.size, cx)
            .font_weight(FontWeight::MEDIUM)
            .child(keycap_text(key))
    }

    /// The keys one cap each, grouped per chord step: `[["Ctrl", "T"]]`.
    fn keycaps(&self, window: &Window, cx: &App) -> Vec<Vec<String>> {
        if self.from_keymap {
            return keymap_keycaps(self.action.as_ref(), cx);
        }
        match window.highest_precedence_binding_for_action(self.action.as_ref()) {
            Some(binding) => binding_caps(&binding, cx),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
#[path = "key_binding_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "key_binding_keymap_tests.rs"]
mod keymap_tests;

#[cfg(test)]
#[path = "key_binding_keycap_tests.rs"]
mod keycap_tests;

#[cfg(test)]
#[path = "key_binding_esc_tests.rs"]
mod esc_tests;
