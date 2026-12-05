//! A tab in a [`crate::TabBar`]: one open request.
//!
//! The tab is a value — the bar owns the selection *and* activation — so a tab can be
//! built once and stamped active or inactive by whoever lays the row out, and a click on
//! it reaches the same [`crate::TabBar`] path the keyboard does (`components/behavior.rs`).
//! It carries the three states REQ-UI-02 asks for: active, dirty (the dot) and pinned.

use gpui::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::ActiveTheme;

use crate::color::Color;
use crate::components::behavior::{Clickable, Disableable, Toggleable, VisibleOnHover};
use crate::components::button::{ClickHandler, IconButton};
use crate::components::label::{Label, LabelSize};
use crate::components::toggle::ToggleState;
use crate::components::tooltip::{PressDismissal, Tooltip};
use crate::h_flex;
use crate::icons::{Icon, IconName, IconSize};
use crate::spacing::DynamicSpacing;
use crate::typography::StyledTypography;
use crate::units::px_to_rems;

/// The dot that says "this tab has unsaved changes".
const DIRTY_DOT_PX: f32 = 6.;

/// The "this tab's content is set" dot (Auth, Body).
const INDICATOR_DOT_PX: f32 = 6.;

/// The accent line under the active section tab.
const UNDERLINE_PX: f32 = 2.;

/// The height of one chip in a segmented bar: compact enough that the switch reads as a
/// control inside the content, not as another row of tabs.
const SEGMENT_HEIGHT_PX: f32 = 22.;

/// The narrowest a pane tab shrinks to before the strip scrolls instead: room for the
/// 12 px lead, a few characters of title and the close button.
pub(crate) const PANE_TAB_MIN_WIDTH_PX: f32 = 96.;
/// The title length from which a pane tab is at least [`PANE_TAB_MIN_WIDTH_PX`] wide
/// anyway, so the floor never widens a short tab.
const PANE_TAB_MIN_WIDTH_LABEL_CHARS: usize = 12;

/// How a [`crate::TabBar`] draws its tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TabStyle {
    /// Open requests across a pane: filled boxes on a band.
    #[default]
    Pane,
    /// Sections of an editor: transparent, underlined when active.
    Section,
    /// A second-level switch: chips in one rounded track, the active chip raised.
    Segmented,
}

/// One tab: a title, an optional icon, and the state a request tab can be in.
#[derive(Clone, IntoElement)]
pub struct Tab {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    active: bool,
    dirty: bool,
    pinned: bool,
    disabled: bool,
    /// A number beside the label (enabled header rows), drawn muted.
    count: Option<usize>,
    /// What the dot beside the label means ("set"), or no dot.
    indicator: Option<SharedString>,
    style: TabStyle,
    width: Option<gpui::Rems>,
    on_activated: Option<ClickHandler>,
    on_close: Option<ClickHandler>,
    on_secondary_mouse_down: Option<SecondaryMouseDownHandler>,
}

/// What a right-click on a [`Tab`] runs: the press, with its window position.
type SecondaryMouseDownHandler = std::rc::Rc<dyn Fn(&gpui::MouseDownEvent, &mut Window, &mut App)>;

impl std::fmt::Debug for Tab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tab")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("active", &self.active)
            .field("dirty", &self.dirty)
            .field("pinned", &self.pinned)
            .finish()
    }
}

impl Tab {
    /// A tab with no icon and no close button.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            active: false,
            dirty: false,
            pinned: false,
            disabled: false,
            count: None,
            indicator: None,
            style: TabStyle::Pane,
            width: None,
            on_activated: None,
            on_close: None,
            on_secondary_mouse_down: None,
        }
    }

    /// A method or kind glyph before the title.
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Show the unsaved-changes dot. The dot never carries the meaning alone — the
    /// tab's tooltip says the tab is unsaved.
    pub fn dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }

    /// Show `count` beside the label (`Headers 8`). `None` shows nothing.
    pub fn count(mut self, count: Option<usize>) -> Self {
        self.count = count;
        self
    }

    /// Show a success dot beside the label; `meaning` says what the dot stands for
    /// ("set") and is part of the accessible label and tooltip, so the state is never
    /// carried by colour alone.
    pub fn indicator(mut self, meaning: Option<SharedString>) -> Self {
        self.indicator = meaning;
        self
    }

    /// The tab's accessible name: its label, then its count or what its dot means.
    pub fn accessible_label(&self) -> SharedString {
        let mut label = self.label.to_string();
        if let Some(count) = self.count {
            label.push_str(&format!(", {count}"));
        }
        if let Some(meaning) = &self.indicator {
            label.push_str(", ");
            label.push_str(meaning);
        }
        label.into()
    }

    /// Pin the tab: pinned tabs are not closed by "close the others".
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    /// Pin this tab to a width (pinned tabs are narrow).
    pub fn width(mut self, width: gpui::Rems) -> Self {
        self.width = Some(width);
        self
    }

    /// Show a close button that runs `handler`. Without it the tab has no close button,
    /// and a disabled tab renders none at all (see [`Disableable`]).
    pub fn on_close(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close = Some(std::rc::Rc::new(handler));
        self
    }

    /// Run `handler` on a right-click on the tab — its context menu. A disabled tab
    /// ignores it, like every other handler (see [`Disableable`]).
    pub fn on_secondary_mouse_down(
        mut self,
        handler: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_secondary_mouse_down = Some(std::rc::Rc::new(handler));
        self
    }

    /// Run `handler` when the tab itself is activated. Only the [`crate::TabBar`] calls
    /// this: the bar routes every activation — a mouse click here and Enter/Space on the
    /// bar — through one path, so the two can never disagree (`components/behavior.rs`)
    /// and the tab carries no public `on_click` of its own.
    pub(crate) fn on_activated(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_activated = Some(std::rc::Rc::new(handler));
        self
    }

    /// Draw in the bar's style ([`crate::TabBar::section`], [`crate::TabBar::segmented`]).
    pub(crate) fn style(mut self, style: TabStyle) -> Self {
        self.style = style;
        self
    }

    /// Whether this tab is disabled: it then offers nothing to click — no activation and
    /// no close button (see [`Disableable`]).
    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// The tab's title, for tooltips and tab lists.
    pub fn label(&self) -> &SharedString {
        &self.label
    }

    /// The tab's identity in the frame: the root of the selectors its chrome is found
    /// under ([`gpui::VisualTestContext::debug_bounds`]).
    pub(crate) fn selector(&self) -> String {
        self.id.to_string()
    }
}

impl Toggleable for Tab {
    fn toggle_state(mut self, state: impl Into<ToggleState>) -> Self {
        self.active = state.into().is_selected();
        self
    }
}

impl Disableable for Tab {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for Tab {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let press = PressDismissal::new(&self.id, false, window, cx);
        let label = self.label.clone();
        let long_title = label.chars().count() >= PANE_TAB_MIN_WIDTH_LABEL_CHARS;
        // Test hooks: `VisualTestContext::debug_bounds` finds this tab and its chrome
        // under these keys.
        let selector = self.selector();
        let close_selector = format!("{selector}-close");
        let dot_selector = format!("{selector}-dot");
        let underline_selector = format!("{selector}-underline");
        let count_selector = format!("{selector}-count");
        let indicator_selector = format!("{selector}-indicator");
        let accessible = self.accessible_label();
        // The row hover that swaps the trailing slot's two glyphs: a dirty tab shows its
        // dot at rest and its close × while the pointer rests on the tab.
        let hover_group = SharedString::from(format!("{selector}-hover"));
        let tooltip_text = if self.dirty {
            SharedString::from(format!("{label} — unsaved changes"))
        } else {
            accessible.clone()
        };
        let colors = cx.theme().colors();
        let active = self.active;
        let disabled = self.disabled;
        let style = self.style;
        let on_activated = self.on_activated;
        let on_secondary_mouse_down = self.on_secondary_mouse_down;

        // A disabled tab offers nothing to click: no close button (the `Disableable`
        // contract is "fires no handler" — see `components/behavior.rs`).
        let close_button = if disabled {
            None
        } else {
            self.on_close.as_ref().map(|on_close| {
                div()
                    .debug_selector(move || close_selector.clone())
                    .flex_none()
                    .child(
                        IconButton::new(
                            (self.id.clone(), "close"),
                            IconName::X,
                            Tooltip::text(format!("Close {label}")),
                        )
                        .size(crate::components::button::ButtonSize::Compact)
                        .icon_size(IconSize::XSmall)
                        // The × is drawn only where the strip offers it: on the active tab,
                        // or where the pointer rests. On a dirty tab the dot has the
                        // slot at rest, so there the × is out of the frame until hover swaps
                        // them; a clean tab's slot keeps its hit target while its × is faded
                        // out, so a click that lands before the reveal still closes.
                        .map(|button| match (self.dirty, active) {
                            (true, _) => button.visible_on_hover(hover_group.clone()),
                            (false, true) => button,
                            (false, false) => button.faded_until_hovered(hover_group.clone()),
                        })
                        .on_click({
                            let on_close = on_close.clone();
                            move |event, window, cx| on_close(event, window, cx)
                        }),
                    )
            })
        };

        h_flex()
            .id(self.id)
            .debug_selector(|| selector)
            .group(hover_group.clone())
            .font_ui(cx)
            .role(Role::Tab)
            .aria_label(tooltip_text.clone())
            .aria_selected(active)
            .items_center()
            // A pane tab gives up title width before the strip overflows: it shrinks to a
            // floor, its title truncating, and only then does the bar scroll. Section and
            // segmented tabs keep their full labels.
            .map(|this| match style {
                // A floor wider than a short title would pad it out, so only a title
                // long enough to fill the floor gets one and truncates; a short one
                // keeps its natural width.
                TabStyle::Pane => this
                    .flex_shrink(1.)
                    .when(long_title, |this| {
                        this.min_w(px_to_rems(PANE_TAB_MIN_WIDTH_PX))
                    })
                    .overflow_hidden(),
                TabStyle::Section | TabStyle::Segmented => this.flex_shrink_0(),
            })
            .map(|this| match style {
                TabStyle::Section => this.gap(DynamicSpacing::Base04.rems(cx)),
                TabStyle::Pane | TabStyle::Segmented => this.gap(DynamicSpacing::Base02.rems(cx)),
            })
            .map(|this| match style {
                // Figma `Tab/Pane`: 12 px before the label, 6 px after the close button.
                TabStyle::Pane => this
                    .pl(DynamicSpacing::Base12.rems(cx))
                    .pr(DynamicSpacing::Base06.rems(cx)),
                TabStyle::Section => this.relative().px(DynamicSpacing::Base12.rems(cx)),
                // Only the selected chip has an outline (board 24:4097): an inactive one
                // is its label plus 8 px a side, so four chips fill the 189 px track.
                TabStyle::Segmented => this
                    .h(px_to_rems(SEGMENT_HEIGHT_PX))
                    .px(DynamicSpacing::Base08.rems(cx))
                    .rounded_sm()
                    .when(active, |this| this.border_1()),
            })
            .when_some(self.width, |this, width| this.w(width))
            // A tooltip only when it adds what the tab does not show: the dirty state, or
            // a label a fixed width may truncate. Repeating a visible label covers the bar.
            .when(
                self.dirty || self.width.is_some() || self.indicator.is_some(),
                |this| press.attach(this, &Tooltip::text(tooltip_text.clone())),
            )
            .map(|this| match (style, active) {
                (TabStyle::Section, true) => this.text_color(colors.text),
                (TabStyle::Section, false) => this.text_color(colors.text_muted),
                (TabStyle::Segmented, true) => this
                    .bg(colors.elevated_surface_background)
                    .border_color(colors.border)
                    .text_color(colors.text),
                (TabStyle::Segmented, false) => this.text_color(colors.text_muted),
                (TabStyle::Pane, true) => this
                    .bg(colors.tab_active_background)
                    .text_color(colors.text_accent),
                (TabStyle::Pane, false) => this
                    .bg(colors.tab_inactive_background)
                    .text_color(colors.text_muted),
            })
            .when(disabled, |this| this.opacity(0.5))
            .hover(|style| {
                if active {
                    style
                } else {
                    style.bg(colors.ghost_element_hover)
                }
            })
            .map(|this| {
                if disabled {
                    this
                } else if let Some(on_activated) = on_activated {
                    this.cursor_pointer().on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        on_activated(event, window, cx);
                    })
                } else {
                    this
                }
            })
            .when_some(
                on_secondary_mouse_down.filter(|_| !disabled),
                |this, handler| {
                    this.on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| {
                        cx.stop_propagation();
                        handler(event, window, cx);
                    })
                },
            )
            .children(self.icon.map(|icon| Icon::new(icon).size(IconSize::Small)))
            .child(
                // `min_w_0` lets the title shrink under its text so `truncate` can draw
                // the ellipsis; the chrome after it stays whole.
                div()
                    .when(long_title, |this| this.min_w_0().overflow_hidden())
                    .when(!long_title, |this| this.flex_none())
                    .child(
                        Label::new(label)
                            .size(LabelSize::Small)
                            .when(style == TabStyle::Section, |label| {
                                label.weight(FontWeight::MEDIUM)
                            })
                            .truncate(),
                    ),
            )
            .children(self.count.map(|count| {
                div()
                    .debug_selector(move || count_selector)
                    .flex_none()
                    .child(
                        Label::new(SharedString::from(count.to_string()))
                            .size(LabelSize::XSmall)
                            .weight(FontWeight::MEDIUM)
                            .color(Color::Muted),
                    )
            }))
            .children(self.indicator.is_some().then(|| {
                div()
                    .debug_selector(move || indicator_selector)
                    .flex_none()
                    .size(px_to_rems(INDICATOR_DOT_PX))
                    .rounded_full()
                    .bg(Color::Success.color(cx))
            }))
            .map(|this| {
                if self.dirty {
                    this.child(
                        div()
                            .debug_selector(move || dot_selector)
                            .flex_none()
                            .size(px_to_rems(DIRTY_DOT_PX))
                            .rounded_full()
                            .bg(colors.text_accent)
                            .map(|this| {
                                if self.on_close.is_some() && !disabled {
                                    // The close × takes the dot's place while the tab is
                                    // hovered: one glyph at a time, never both.
                                    this.group_hover(hover_group.clone(), |style| style.invisible())
                                } else {
                                    this
                                }
                            }),
                    )
                } else {
                    this
                }
            })
            .children(
                self.pinned
                    .then(|| Icon::new(IconName::Pin).size(IconSize::XSmall)),
            )
            .children(close_button)
            .when(style == TabStyle::Section && active, |this| {
                this.child(
                    div()
                        .debug_selector(move || underline_selector)
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px_to_rems(UNDERLINE_PX))
                        .bg(colors.border_selected),
                )
            })
    }
}

#[cfg(test)]
#[path = "tab_tooltip_tests.rs"]
mod tooltip_tests;

#[cfg(test)]
#[path = "tab_badge_tests.rs"]
mod badge_tests;

#[cfg(test)]
#[path = "segment_and_bare_button_tests.rs"]
mod segment_and_bare_button_tests;
