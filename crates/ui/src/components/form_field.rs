//! A labelled form field: the caption above a field, the boxed field itself, and the
//! help text or inline error under it — one field's whole story in one place.
//!
//! `Decision:` this is the smallest thing that makes two dialogs look like one product
//! (the [`Modal`] frame's own rule): without it every form lays out its own
//! label/field/error trio, and "inline next to the field" means something different in
//! each. The field *widget* stays the caller's (a [`TextInput`], a [`TextArea`], a
//! future date picker) — this wraps whatever it is in the shared caption, box and
//! error slot. The box and caption come from the design pack's field anatomy
//! (`docs/postman_redesign_pack/01_specs/design_system.md` › Feedback: `InlineError` is
//! the error that lives with its field).

use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::color::Color;
use crate::components::label::{Label, LabelSize};
use crate::spacing::DynamicSpacing;
use crate::{h_flex, v_flex};

/// The field box's height, from the Figma Components page's `TextInput` set (28 px).
/// A minimum, not a fixed height: a multi-line [`TextArea`] inside the box still grows.
pub const FIELD_BOX_HEIGHT_PX: f32 = 28.;

/// A dialog form field's box height (board 21:1499: 34 px — 6 px padding around a
/// 20 px line, inside a 1 px border). Also a minimum, so a text area still grows.
pub const FORM_FIELD_BOX_HEIGHT_PX: f32 = 34.;

/// The box's height when a [`FormField::trailing`] control sits beside it (board
/// 25:2938: a 30 px box beside a 28 px button).
pub const FORM_FIELD_TRAILING_BOX_HEIGHT_PX: f32 = 30.;

/// One labelled field: `label` over `content`, with `hint` or `error` under it.
#[derive(IntoElement)]
pub struct FormField {
    name: SharedString,
    label: SharedString,
    content: Option<AnyElement>,
    hint: Option<SharedString>,
    error: Option<SharedString>,
    disabled: bool,
    show_caption: bool,
    focus: Option<FocusHandle>,
    trailing: Option<AnyElement>,
}

impl FormField {
    /// A field named `label`, identified by the stable `name` (its test selectors derive
    /// from it).
    pub fn new(name: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            content: None,
            hint: None,
            error: None,
            disabled: false,
            show_caption: true,
            focus: None,
            trailing: None,
        }
    }

    /// The widget's focus handle: while it (or anything in it) has focus the box draws
    /// its border in `border_focused` (boards 25:2736, 26:418), so the hosted input can
    /// drop its own ring (`without_focus_ring()`). An error border still wins.
    pub fn focus_handle(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// A control beside the box, outside it, on the box's row: `Browse…` next to a
    /// Location field (board 25:2938: 6 px apart; the box is 30 px tall on that row).
    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    /// Draw no caption above the box — the dialog's title already names the one field.
    /// The label stays the field's accessible name.
    pub fn without_caption(mut self) -> Self {
        self.show_caption = false;
        self
    }

    /// Draw the box as turned off: the disabled fill, border and text from the theme.
    /// The widget inside still decides whether it takes input.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The field widget itself.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// Help text under the field: what it wants, when nothing has gone wrong.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// The inline error under the field. It replaces the hint: the error is what the
    /// field needs saying now.
    pub fn error(mut self, error: impl Into<SharedString>) -> Self {
        self.error = Some(error.into());
        self
    }

    /// The selector the caption of field `name` paints under (tests find it by this).
    pub fn label_selector(name: &str) -> String {
        format!("form-field-{name}-label")
    }

    /// The selector the box of field `name` paints under.
    pub fn box_selector(name: &str) -> String {
        format!("form-field-{name}-box")
    }

    /// The selector the hint of field `name` paints under.
    pub fn hint_selector(name: &str) -> String {
        format!("form-field-{name}-hint")
    }

    /// The selector the inline error of field `name` paints under.
    pub fn error_selector(name: &str) -> String {
        format!("form-field-{name}-error")
    }
}

impl RenderOnce for FormField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let label_selector = Self::label_selector(&self.name);
        let hint_selector = Self::hint_selector(&self.name);
        let error_selector = Self::error_selector(&self.name);
        let box_selector = Self::box_selector(&self.name);
        let error = self.error;
        let has_error = error.is_some();
        let hint = self.hint;
        let disabled = self.disabled;
        let focused = self
            .focus
            .as_ref()
            .is_some_and(|focus| focus.contains_focused(window, cx));
        let (box_background, box_border) = box_colors(disabled, has_error, focused, cx);
        let trailing = self.trailing;
        let has_trailing = trailing.is_some();
        v_flex()
            .id(ElementId::from(self.name.to_string()))
            .w_full()
            .min_w_0()
            .gap(DynamicSpacing::Base02.rems(cx))
            // The caption is the field's accessible name: a group label around the
            // widget, so a screen reader announces "Name" before the field it is for.
            .role(gpui::Role::Group)
            .aria_label(self.label.clone())
            .when(self.show_caption, |this| {
                this.child(
                    div().debug_selector(move || label_selector).child(
                        Label::new(self.label)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
                )
            })
            .map(|field| {
                let field_box = div()
                    .debug_selector(move || box_selector)
                    .w_full()
                    .min_w_0()
                    .min_h(px(if has_trailing {
                        FORM_FIELD_TRAILING_BOX_HEIGHT_PX
                    } else {
                        FORM_FIELD_BOX_HEIGHT_PX
                    }))
                    .flex()
                    .flex_col()
                    .justify_center()
                    // Figma pads the box 8 px; a `TextInput` brings its own 4 px, so the
                    // box adds the other 4 and the text starts where Figma puts it.
                    .px(DynamicSpacing::Base04.rems(cx))
                    .bg(box_background)
                    .border_1()
                    // A broken field's box takes the error's colour too, beside the
                    // message under it — the state is never colour-only.
                    .border_color(box_border)
                    .when(disabled, |this| this.text_color(Color::Disabled.color(cx)))
                    .rounded_sm()
                    .children(self.content);
                match trailing {
                    Some(trailing) => field.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(DynamicSpacing::Base06.rems(cx))
                            .child(field_box.flex_1())
                            .child(div().flex_none().child(trailing)),
                    ),
                    None => field.child(field_box),
                }
            })
            .map(|field| match (error, hint) {
                (Some(error), _) => field.child(
                    div()
                        .debug_selector(move || error_selector)
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                ),
                (None, Some(hint)) => field.child(
                    div()
                        .debug_selector(move || hint_selector)
                        .child(Label::new(hint).size(LabelSize::Small).color(Color::Muted)),
                ),
                (None, None) => field,
            })
    }
}

/// The selector [`field_box`] paints under (a host may replace it with its own).
pub const FIELD_BOX_SELECTOR: &str = "field-box";

/// The one bordered box a single-line field outside a [`FormField`] sits in: a 1 px
/// rounded border that turns `border_focused` while `focus` (or anything in it) has
/// focus, the text inset 8 px inside it, children centred on the row.
///
/// `Decision:` the box is the field's only focus indicator. The hosted `TextInput` is
/// built with `in_field_box()` (no padding, no ring of its own), so there is never a
/// ring drawn inside the border and the text starts at the box's own padding — the
/// same 9 px from the outer edge a [`FormField`] box gives (fix-input-box). Hosts add
/// a leading icon, width, height or fill on the returned `Div`.
pub fn field_box(focus: &FocusHandle, window: &Window, cx: &App) -> Div {
    let colors = cx.theme().colors();
    h_flex()
        .debug_selector(|| FIELD_BOX_SELECTOR.to_string())
        .min_w_0()
        .items_center()
        .px(DynamicSpacing::Base08.rems(cx))
        .border_1()
        .rounded_sm()
        .border_color(if focus.contains_focused(window, cx) {
            colors.border_focused
        } else {
            colors.border
        })
}

/// The box's fill and border: disabled beats error, error beats focus.
pub(crate) fn box_colors(
    disabled: bool,
    has_error: bool,
    focused: bool,
    cx: &App,
) -> (gpui::Hsla, gpui::Hsla) {
    let colors = cx.theme().colors();
    if disabled {
        (colors.element_disabled, colors.border_disabled)
    } else if has_error {
        (colors.editor_background, Color::Error.color(cx))
    } else if focused {
        (colors.editor_background, colors.border_focused)
    } else {
        (colors.editor_background, colors.border)
    }
}

/// A dialog's Tab and Shift-Tab: move focus through `order` and wrap, so focus never
/// leaves the form for what is behind it. Returns whether the key was a focus move (the
/// caller then stops its propagation).
pub fn cycle_focus(
    order: &[FocusHandle],
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let modifiers = event.keystroke.modifiers;
    if event.keystroke.key != "tab"
        || modifiers.control
        || modifiers.alt
        || modifiers.platform
        || modifiers.function
        || order.is_empty()
    {
        return false;
    }
    let count = order.len();
    let current = order.iter().position(|handle| handle.is_focused(window));
    let next = match (current, modifiers.shift) {
        (Some(index), false) => (index + 1) % count,
        (Some(index), true) => (index + count - 1) % count,
        (None, false) => 0,
        (None, true) => count - 1,
    };
    if let Some(handle) = order.get(next) {
        window.focus(handle, cx);
    }
    true
}

#[cfg(test)]
#[path = "form_field_box_tests.rs"]
mod box_tests;

#[cfg(test)]
#[path = "form_field_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "form_field_focus_trailing_tests.rs"]
mod focus_trailing_tests;
