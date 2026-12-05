//! The dock: the container a workspace edge's panels live in (PRD §3).
//!
//! A dock is pinned to one edge of the workspace, is open or closed, and holds the
//! [`PanelHandle`]s feature crates register for its edge: a full-width panel header row
//! above the active one — the panel's title in the default text colour at the left, the
//! dock's actions at the right — like the workbench blueprint's sidebar and Console bar
//! headers. An open dock with no panel renders an empty container of its fixed size — and
//! a closed dock renders nothing at all, so the shell lays out around it.

use gpui::{AnyView, Context, FocusHandle, IntoElement, ParentElement, Render, Role, Window, div};
use pustman_actions::palette;
use std::cmp::Ordering;
use ui::prelude::*;
use ui::{SelectNext, SelectPrevious};

use crate::panel::PanelHandle;

/// The left dock's width: the design reference's `layout.collectionSidebar`, 248 px.
const LEFT_DOCK_WIDTH_PX: f32 = 248.;

/// The icon rail's width: the workbench blueprint's 48 px activity rail.
pub(crate) const RAIL_WIDTH_PX: f32 = 48.;

/// One rail entry's box: the blueprint's 38 × 40 px item.
const RAIL_ITEM_WIDTH_PX: f32 = 38.;
const RAIL_ITEM_HEIGHT_PX: f32 = 40.;

/// The key context the rail answers Up and Down in ([`init`]).
const RAIL_CONTEXT: &str = "DockRail";

/// Bind the rail's arrows: Up and Down move the keyboard between its entries;
/// Enter and Space on the focused entry activate it, as a click does.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("up", SelectPrevious, Some(RAIL_CONTEXT)),
        gpui::KeyBinding::new("down", SelectNext, Some(RAIL_CONTEXT)),
    ]);
}

/// The rail's Help entry: its element id and test selector.
pub(crate) const RAIL_HELP_ID: &str = "dock-rail-help";

/// The bottom dock's height. The design reference fixes no console height; REQ-UI-01/04 make docks
/// resizable and persist their size, so until then the console sits in a 200 px strip.
const BOTTOM_DOCK_HEIGHT_PX: f32 = 200.;

/// The smallest and largest size a dock may take. A restored size is local, untrusted
/// data (SQLite rows), so it is clamped into the range a usable dock can have.
pub(crate) const MIN_DOCK_SIZE_PX: f32 = 64.;
const MAX_DOCK_SIZE_PX: f32 = 2048.;

/// Which edge of the workspace a dock is pinned to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockPosition {
    /// The left edge: collections, environments and history (REQ-UI-01).
    Left,
    /// The bottom edge: the console (REQ-UI-04).
    Bottom,
}

impl DockPosition {
    /// The dock's stable element id and test selector: fixed strings, one per singleton
    /// region of the shell.
    pub fn element_id(self) -> &'static str {
        match self {
            Self::Left => "left-dock",
            Self::Bottom => "bottom-dock",
        }
    }

    /// The size this dock renders at until something resizes or restores another: its
    /// width for [`DockPosition::Left`], its height for [`DockPosition::Bottom`].
    pub fn default_size_px(self) -> f32 {
        match self {
            Self::Left => LEFT_DOCK_WIDTH_PX,
            Self::Bottom => BOTTOM_DOCK_HEIGHT_PX,
        }
    }
}

/// One edge of the workspace: open or closed, holding the panels registered for it and
/// showing one of them at a time behind its panel header row.
pub struct Dock {
    position: DockPosition,
    is_open: bool,
    /// Open but folded down to its panel header row: a one-line strip instead of
    /// a 200 px pane taking room from the request. Only the bottom dock folds;
    /// [`Self::is_open`] stays true, because the strip is on screen.
    collapsed: bool,
    /// The strip is this dock's resting state ([`Self::rest_as_strip`]): toggling moves
    /// between strip and full height and never hides the dock.
    rests_as_strip: bool,
    /// Hidden is this dock's resting state and it never folds to the strip
    /// ([`Self::rest_hidden`]): the status bar already names the panel, so a strip
    /// repeats it.
    rests_hidden: bool,
    /// A saved layout was applied ([`Self::apply_saved_layout`]); from then on the resting
    /// default must not overwrite it, whichever of the two arrives first.
    saved_layout_applied: bool,
    /// The strip's expand button: where the keyboard goes when the dock folds with focus
    /// inside its panel, so focus never lands on an element that is gone.
    expand_focus: FocusHandle,
    /// The resize handle's focus target (`dock_resize`): a tab stop the arrows resize.
    pub(crate) resize_focus: FocusHandle,
    size_px: f32,
    panels: Vec<Box<dyn PanelHandle>>,
    active_panel: Option<usize>,
    /// Each rail entry's focus handle, keyed by panel id: the entry is a tab stop, and
    /// a stable handle keeps keyboard focus on it across redraws.
    rail_focus: Vec<(&'static str, FocusHandle)>,
}

impl Dock {
    /// A dock at `position`, open and at its default size — the workspace opens with both
    /// docks visible.
    pub fn new(position: DockPosition, cx: &mut Context<Self>) -> Self {
        Self {
            position,
            is_open: true,
            collapsed: false,
            rests_as_strip: false,
            rests_hidden: false,
            saved_layout_applied: false,
            expand_focus: cx.focus_handle().tab_stop(true),
            resize_focus: cx.focus_handle().tab_stop(true),
            size_px: position.default_size_px(),
            panels: Vec::new(),
            active_panel: None,
            rail_focus: Vec::new(),
        }
    }

    /// Which edge this dock is pinned to.
    pub fn position(&self) -> DockPosition {
        self.position
    }

    /// Whether the dock is showing.
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// The size this dock renders at (REQ-UI-01/04): its width for
    /// [`DockPosition::Left`], its height for [`DockPosition::Bottom`].
    pub fn size_px(&self) -> f32 {
        self.size_px
    }

    /// Resize the dock (REQ-UI-01/04). A size read back from the local store is clamped
    /// — see [`MIN_DOCK_SIZE_PX`].
    pub fn set_size_px(&mut self, size_px: f32, cx: &mut Context<Self>) {
        self.size_px = size_px.clamp(MIN_DOCK_SIZE_PX, MAX_DOCK_SIZE_PX);
        cx.notify();
    }

    /// Show or hide the dock.
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.is_open = open;
        cx.notify();
    }

    /// Whether the dock shows only its header strip ([`Self::set_collapsed`]).
    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    /// Fold the dock down to its header strip, or unfold it to its full size. Only the
    /// bottom dock folds: the left dock has its rail for that, so it ignores this.
    pub fn set_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        self.collapsed = collapsed && self.position == DockPosition::Bottom;
        cx.notify();
    }

    /// Make the strip this dock's resting state: it folds to the strip now —
    /// unless a saved layout was already applied, which wins — and from here on
    /// toggling moves between strip and full height instead of hiding the dock.
    pub fn rest_as_strip(&mut self, cx: &mut Context<Self>) {
        if self.position != DockPosition::Bottom {
            return;
        }
        self.rests_as_strip = true;
        if !self.saved_layout_applied {
            self.is_open = true;
            self.collapsed = true;
        }
        cx.notify();
    }

    /// Make hidden this dock's resting state, with no strip: it hides now — unless a
    /// saved layout was already applied, which wins — and from here on toggling moves
    /// between hidden and full height. A saved folded layout reads as hidden.
    pub fn rest_hidden(&mut self, cx: &mut Context<Self>) {
        self.rests_hidden = true;
        if self.saved_layout_applied {
            if self.collapsed {
                self.is_open = false;
                self.collapsed = false;
            }
        } else {
            self.is_open = false;
            self.collapsed = false;
        }
        cx.notify();
    }

    /// Apply the layout saved for this dock (`restore.rs`): it replaces whatever default
    /// the dock holds and marks the dock as restored, so a resting default set later
    /// ([`Self::rest_as_strip`]) leaves it alone.
    pub fn apply_saved_layout(
        &mut self,
        is_open: bool,
        collapsed: bool,
        size_px: f32,
        cx: &mut Context<Self>,
    ) {
        self.saved_layout_applied = true;
        let folded_without_strip = self.rests_hidden && collapsed;
        self.is_open = is_open && !folded_without_strip;
        self.set_collapsed(collapsed && !folded_without_strip, cx);
        self.set_size_px(size_px, cx);
    }

    /// The strip's expand button's focus handle.
    #[cfg(test)]
    pub(crate) fn expand_focus_handle(&self) -> &FocusHandle {
        &self.expand_focus
    }

    /// Flip between hidden and showing — or, for a dock that rests as a strip, between
    /// strip and full height. A hidden or folded dock counts as asking to be seen.
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.rests_as_strip {
            let unfold = !self.is_open || self.collapsed;
            self.is_open = true;
            self.set_collapsed(!unfold, cx);
            return;
        }
        if self.is_open && self.collapsed {
            self.set_collapsed(false, cx);
            return;
        }
        self.collapsed = false;
        self.set_open(!self.is_open, cx);
    }

    /// [`Self::toggle`] from a key or a click: when it folds the dock with the keyboard
    /// inside the panel, the keyboard moves to the strip's expand button — the panel is
    /// no longer drawn, and focus on an undrawn element is focus nowhere.
    pub fn toggle_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle(cx);
        self.keep_focus_on_screen(window, cx);
    }

    /// Fold to the strip from the open console's header action, keeping focus visible.
    fn fold_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_collapsed(true, cx);
        self.keep_focus_on_screen(window, cx);
    }

    fn keep_focus_on_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows_strip() {
            return;
        }
        let focus_in_panel = self
            .panels
            .iter()
            .any(|panel| panel.focus_handle(cx).contains_focused(window, cx));
        if focus_in_panel {
            window.focus(&self.expand_focus, cx);
        }
    }

    /// The panels this dock holds, in registration order.
    pub fn panels(&self) -> &[Box<dyn PanelHandle>] {
        &self.panels
    }

    /// The active panel's view, if this dock holds one.
    pub fn panel(&self) -> Option<AnyView> {
        self.active_panel
            .and_then(|index| self.panels.get(index))
            .map(|panel| panel.to_any_view())
    }

    /// Put a panel in this dock; the first panel added becomes the active one. A panel
    /// registered under an id this dock already holds replaces that entry in place —
    /// same slot, same selection — so re-registration can never duplicate an entry.
    pub fn add_panel(&mut self, panel: Box<dyn PanelHandle>, cx: &mut Context<Self>) {
        let panel_id = panel.panel_id(cx);
        match self
            .panels
            .iter()
            .position(|registered| registered.panel_id(cx) == panel_id)
        {
            Some(index) => {
                if let Some(registered) = self.panels.get_mut(index) {
                    *registered = panel;
                }
            }
            None => {
                if !self.rail_focus.iter().any(|(id, _)| *id == panel_id) {
                    self.rail_focus
                        .push((panel_id, cx.focus_handle().tab_stop(true)));
                }
                self.panels.push(panel);
                if self.active_panel.is_none() {
                    self.active_panel = Some(self.panels.len().saturating_sub(1));
                }
            }
        }
        cx.notify();
    }

    /// Drop the entry registered under `panel_id`, if this dock holds one: the other
    /// half of moving a panel to another dock by re-registering its id there
    /// — without it, this dock keeps an entry for a panel that now lives
    /// elsewhere. The selection follows the entry out: the panel that takes its slot
    /// becomes active, or the dock empties.
    pub fn remove_panel(&mut self, panel_id: &str, cx: &mut Context<Self>) {
        let index = match self
            .panels
            .iter()
            .position(|registered| registered.panel_id(cx) == panel_id)
        {
            Some(index) => index,
            None => return,
        };
        self.panels.remove(index);
        self.rail_focus.retain(|(id, _)| *id != panel_id);
        self.active_panel = self
            .active_panel
            .and_then(|active| match active.cmp(&index) {
                Ordering::Less => Some(active),
                Ordering::Equal => Some(index.min(self.panels.len().checked_sub(1)?)),
                Ordering::Greater => Some(active - 1),
            });
        cx.notify();
    }

    /// Show the panel registered under `panel_id` and move keyboard focus into it. An
    /// unknown id is ignored — a stale click must not panic or clear the selection.
    pub fn activate_panel(&mut self, panel_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self
            .panels
            .iter()
            .position(|registered| registered.panel_id(cx) == panel_id)
        else {
            return;
        };
        self.active_panel = Some(index);
        // Activation moves the keyboard into the panel (below), and focus inside a folded
        // strip would be focus on nothing drawn — so any activation unfolds. Every caller
        // is a user's choice (a header or rail click, a panel's "+ New", History's
        // show action); registration never activates, so a panel never unfolds itself.
        self.collapsed = false;
        cx.notify();
        if let Some(panel) = self.panels.get(index) {
            let focus_handle = panel.focus_handle(cx);
            window.focus(&focus_handle, cx);
        }
    }

    /// The focus handle of `panel_id`'s rail entry.
    pub(crate) fn rail_focus_handle(&self, panel_id: &str) -> Option<&FocusHandle> {
        self.rail_focus
            .iter()
            .find(|(id, _)| *id == panel_id)
            .map(|(_, handle)| handle)
    }

    /// Up/Down on the rail: move the keyboard to the entry above or below the focused
    /// one, wrapping at the ends. Focus only — Enter or Space then switches the view, so
    /// walking the rail never yanks the sidebar around.
    fn step_rail_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.rail_focus.len();
        let Some(current) = self
            .rail_focus
            .iter()
            .position(|(_, handle)| handle.is_focused(window))
        else {
            return;
        };
        let next = if forward {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        if let Some((_, handle)) = self.rail_focus.get(next) {
            window.focus(handle, cx);
        }
    }

    fn rail_select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        self.step_rail_focus(true, window, cx);
    }

    fn rail_select_previous(
        &mut self,
        _: &SelectPrevious,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_rail_focus(false, window, cx);
    }

    /// The active panel's id, if this dock holds a panel.
    pub fn active_panel_id(&self, cx: &App) -> Option<&'static str> {
        self.active_panel
            .and_then(|index| self.panels.get(index))
            .map(|panel| panel.panel_id(cx))
    }

    /// A rail entry was activated: show the dock if it was hidden, switch to the entry's
    /// panel and move the keyboard into it.
    pub fn show_panel(&mut self, panel_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.is_open = true;
        self.activate_panel(panel_id, window, cx);
        cx.notify();
    }

    /// The left dock's icon rail (the blueprint's activity rail): one entry per
    /// panel — the active one on a raised, outlined box with an accent glyph — and Help
    /// at the bottom, which opens the command palette. It stays while the sidebar is
    /// hidden, so a click brings the sidebar back on the panel the user asked for.
    fn rail(&self, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        let active = self.is_open.then(|| self.active_panel.unwrap_or(0));
        v_flex()
            .id("dock-rail")
            .debug_selector(|| "dock-rail".to_owned())
            .key_context(RAIL_CONTEXT)
            .on_action(cx.listener(Self::rail_select_next))
            .on_action(cx.listener(Self::rail_select_previous))
            .role(Role::TabList)
            .aria_label(SharedString::new_static("Sidebar views"))
            .flex_none()
            .h_full()
            .w(px_to_rems(RAIL_WIDTH_PX))
            .items_center()
            .py(DynamicSpacing::Base06.rems(cx))
            .gap(DynamicSpacing::Base03.rems(cx))
            .bg(colors.surface_background)
            .border_r_1()
            .border_color(colors.border_variant)
            .children(self.panels.iter().enumerate().map(|(index, panel)| {
                let panel_id = panel.panel_id(cx);
                rail_item(
                    panel_id,
                    self.rail_focus_handle(panel_id).cloned(),
                    panel.title(cx),
                    panel.icon(cx),
                    active == Some(index),
                    cx.listener(move |dock, _: &ClickEvent, window, cx| {
                        dock.show_panel(panel_id, window, cx);
                    }),
                    cx,
                )
            }))
            .child(div().flex_1())
            .child(
                div().debug_selector(|| RAIL_HELP_ID.to_owned()).child(
                    IconButton::new(
                        RAIL_HELP_ID,
                        IconName::Info,
                        Tooltip::text("Help — search every command"),
                    )
                    .size(ButtonSize::Large)
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(palette::Toggle), cx);
                    }),
                ),
            )
            .into_any_element()
    }

    /// The panel header row above the active panel: the active panel's title in the
    /// default text colour at the left and the dock's actions at the right. The other
    /// panels this dock holds are actions too — their entries switch to them. A dock
    /// draws the row only while it holds at least one panel.
    fn panel_header(&self, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        if self.panels.is_empty() {
            return None;
        }
        if self.shows_strip() {
            let expand = self.expand_action(cx).into_any_element();
            return Some(self.strip(expand, cx).into_any_element());
        }
        // Board 24:4097: the open console's header is the same 24 px bar as its strip,
        // with the hide action in place of expand.
        if self.position == DockPosition::Bottom {
            let hide = self.hide_action(cx).into_any_element();
            return Some(self.strip(hide, cx).into_any_element());
        }
        let colors = cx.theme().colors();
        // Beside the rail the header names only the active panel: the rail already
        // holds every panel's switch, so the header carries no second copy of them.
        let active = self
            .active_panel
            .and_then(|index| self.panels.get(index))
            .or_else(|| self.panels.first());
        let panel_actions = active
            .map(|panel| panel.header_actions(cx))
            .unwrap_or_default();
        let title = active.map(|panel| {
            let panel_id = panel.panel_id(cx);
            panel_title(
                panel_id,
                panel.title(cx),
                panel.icon(cx),
                // The handler runs when the click is dispatched — never inside
                // render — and reaches the dock through `cx.listener`, so no view
                // is updated re-entrantly.
                cx.listener(move |dock, _: &ClickEvent, window, cx| {
                    dock.activate_panel(panel_id, window, cx);
                }),
            )
        });
        let position = self.position;
        Some(
            h_flex()
                .w_full()
                .flex_none()
                .pl(DynamicSpacing::Base06.rems(cx))
                // The row ends in icon buttons, which already pad themselves.
                .pr(DynamicSpacing::Base02.rems(cx))
                .py(DynamicSpacing::Base04.rems(cx))
                .gap(DynamicSpacing::Base02.rems(cx))
                .border_b_1()
                .border_color(colors.border_variant)
                .debug_selector(move || dock_header_selector(position))
                .children(title)
                .child(div().flex_1())
                .children(panel_actions)
                .child(self.hide_action(cx))
                .into_any_element(),
        )
    }

    /// The collapsed strip (board 9:337 "console (collapsed)"): a 24 px bar with the
    /// active panel's 12 px icon and 10 px title, and the expand action at the right.
    fn strip(&self, trailing: gpui::AnyElement, cx: &Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let position = self.position;
        let active = self
            .active_panel
            .and_then(|index| self.panels.get(index))
            .or_else(|| self.panels.first());
        let title = active.map(|panel| {
            let panel_id = panel.panel_id(cx);
            let title = panel.title(cx);
            h_flex()
                .id(dock_panel_selector(panel_id))
                .debug_selector(move || dock_panel_selector(panel_id))
                .role(Role::Button)
                .aria_label(title.clone())
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .gap(DynamicSpacing::Base06.rems(cx))
                .child(
                    Icon::new(panel.icon(cx))
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .child(
                    div()
                        .text_size(TextSize::XSmall.rems(cx))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(colors.text_muted)
                        .child(title),
                )
                .on_click(cx.listener(move |dock, _: &ClickEvent, window, cx| {
                    dock.activate_panel(panel_id, window, cx);
                }))
        });
        h_flex()
            .w_full()
            .flex_none()
            .h(DynamicSpacing::Base24.rems(cx))
            .px(DynamicSpacing::Base08.rems(cx))
            .gap(DynamicSpacing::Base06.rems(cx))
            .debug_selector(move || dock_header_selector(position))
            .children(title)
            .child(div().flex_1())
            .child(trailing)
    }

    /// Whether the dock draws as its header strip only: collapsed, and an edge where a
    /// strip reads as a bar — the bottom one. The left dock keeps its rail for that.
    fn shows_strip(&self) -> bool {
        self.collapsed && self.position == DockPosition::Bottom
    }

    /// The collapsed strip's rightmost action: unfold the dock — what `ToggleConsole`
    /// does from the keyboard.
    fn expand_action(&self, cx: &Context<Self>) -> impl IntoElement {
        let selector = dock_expand_selector(self.position);
        div().debug_selector(move || selector.clone()).child(
            IconButton::new(
                format!("dock-expand-button-{}", self.position.element_id()),
                IconName::ChevronUp,
                Tooltip::for_action("Show console", &pustman_actions::workspace::ToggleConsole),
            )
            .focus_handle(self.expand_focus.clone())
            .size(ButtonSize::Compact)
            .icon_size(IconSize::XSmall)
            .on_click(cx.listener(|dock, _event, _window, cx| dock.set_collapsed(false, cx))),
        )
    }

    /// The panel header's rightmost action: hide the dock — what `ToggleSidebar` /
    /// `ToggleConsole` do from the keyboard. Without it the dock could only be hidden
    /// from the keyboard.
    fn hide_action(&self, cx: &Context<Self>) -> impl IntoElement {
        let selector = dock_hide_selector(self.position);
        let (icon, label) = match self.position {
            DockPosition::Left => (IconName::ChevronLeft, "Hide sidebar"),
            // A console that rests as a strip folds back to it rather than vanishing.
            DockPosition::Bottom if self.rests_as_strip => {
                (IconName::ChevronDown, "Collapse console")
            }
            DockPosition::Bottom => (IconName::ChevronDown, "Hide console"),
        };
        div().debug_selector(move || selector.clone()).child(
            IconButton::new(
                format!("dock-hide-button-{}", self.position.element_id()),
                icon,
                Tooltip::text(label),
            )
            .map(|button| match self.position {
                // The dense size (a documented 22 px exception) keeps the left dock's
                // row of icon switches and hide action within its narrow header.
                DockPosition::Left => button.size(ButtonSize::Default),
                // The 24 px header bar takes the strip's 12 px chevron (board 24:4097).
                DockPosition::Bottom => {
                    button.size(ButtonSize::Compact).icon_size(IconSize::XSmall)
                }
            })
            .on_click(cx.listener(|dock, _event, window, cx| {
                if dock.rests_as_strip {
                    dock.fold_in(window, cx);
                } else {
                    dock.set_open(false, cx);
                }
            })),
        )
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.position == DockPosition::Left {
            let rail = self.rail(cx);
            let viewport = crate::dock_resize::design_viewport(window);
            let body =
                (self.is_open && !self.yields_to_center(viewport)).then(|| self.body(window, cx));
            return h_flex()
                .h_full()
                .flex_none()
                .child(rail)
                .children(body)
                .into_any_element();
        }
        if !self.is_open {
            return div().into_any_element();
        }
        self.body(window, cx)
    }
}

impl Dock {
    /// The dock itself: the panel header row over the active panel.
    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let size_px = self.rendered_size_px(crate::dock_resize::design_viewport(window));
        let resizable = !self.shows_strip();
        let handle = resizable.then(|| self.resize_handle(cx));
        let header = self.panel_header(cx);
        let active_panel = self.panel();
        let colors = cx.theme().colors();
        let element_id = self.position.element_id();
        v_flex()
            .id(element_id)
            .debug_selector(|| element_id.to_owned())
            .flex_none()
            .relative()
            .overflow_hidden()
            .bg(colors.panel_background)
            .on_drag_move(cx.listener(Self::handle_resize_drag))
            .map(|this| match self.position {
                DockPosition::Left => this
                    .w(px_to_rems(size_px))
                    .h_full()
                    .border_r_1()
                    .border_color(colors.border_variant),
                DockPosition::Bottom if self.shows_strip() => this
                    .w_full()
                    .border_t_1()
                    .border_color(colors.border_variant),
                DockPosition::Bottom => this
                    .w_full()
                    .h(px_to_rems(size_px))
                    .border_t_1()
                    .border_color(colors.border_variant),
            })
            .children(header)
            .children(
                active_panel
                    .filter(|_| !self.shows_strip())
                    .map(|panel| div().flex_1().min_h_0().child(panel)),
            )
            // Last, so the handle paints over the dock's edge without taking layout room.
            .children(handle)
            .into_any_element()
    }
}

/// The debug selector and element id of one panel's rail entry.
pub(crate) fn dock_rail_selector(panel_id: &str) -> String {
    format!("dock-rail-{panel_id}")
}

/// One rail entry: the panel's icon in a 38 × 40 box, named by its tooltip and
/// accessible label. The selected entry is not marked by colour alone: it sits on a
/// raised, outlined box, and says so to assistive tech (`aria_selected`).
fn rail_item(
    panel_id: &'static str,
    focus_handle: Option<FocusHandle>,
    title: SharedString,
    icon: IconName,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let colors = cx.theme().colors();
    let selector = dock_rail_selector(panel_id);
    let id = selector.clone();
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .role(Role::Tab)
        .aria_label(title.clone())
        .aria_selected(selected)
        .map(|item| match focus_handle.as_ref() {
            Some(handle) => item.track_focus(handle),
            None => item.focusable().tab_stop(true),
        })
        .cursor_pointer()
        .flex_none()
        .w(px_to_rems(RAIL_ITEM_WIDTH_PX))
        .h(px_to_rems(RAIL_ITEM_HEIGHT_PX))
        .items_center()
        .justify_center()
        .rounded_md()
        .border_1()
        .map(|item| {
            if selected {
                item.bg(colors.panel_background)
                    .border_color(colors.border_variant)
            } else {
                item.border_color(colors.border_transparent)
                    .hover(|item| item.bg(colors.ghost_element_hover))
            }
        })
        .focus_visible(|item| item.border_color(colors.border_focused))
        .tooltip(Tooltip::text(title).builder())
        .child(Icon::new(icon).size(IconSize::Medium).color(if selected {
            Color::Accent
        } else {
            Color::Muted
        }))
        .on_click(on_click)
}

/// The debug selector [`panel_entry`] puts on one panel's entry — the one string
/// tests hand to `VisualTestContext::debug_bounds` — and the entry's element id.
pub(crate) fn dock_panel_selector(panel_id: &str) -> String {
    format!("dock-panel-{panel_id}")
}

/// The debug selector the dock's panel header row carries.
pub(crate) fn dock_header_selector(position: DockPosition) -> String {
    format!("dock-header-{}", position.element_id())
}

/// The debug selector the collapsed strip's expand action carries.
pub(crate) fn dock_expand_selector(position: DockPosition) -> String {
    format!("dock-expand-{}", position.element_id())
}

/// The debug selector the panel header's hide action carries.
pub(crate) fn dock_hide_selector(position: DockPosition) -> String {
    format!("dock-hide-{}", position.element_id())
}

/// The left dock header's title: the active panel's name in the default text colour.
/// The hitbox is keyed by the panel id — never by an index — so hover, focus and test
/// hitboxes survive panels being added or replaced.
fn panel_title(
    panel_id: &'static str,
    title: SharedString,
    icon: IconName,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    // `Transparent` keeps the default text colour (`ButtonStyle::text_color`) rather
    // than a tinted selector chip, and `Medium` makes it a header row, not a tiny pill.
    h_flex()
        .id(dock_panel_selector(panel_id))
        .debug_selector(move || dock_panel_selector(panel_id))
        .child(
            Button::new(format!("dock-panel-button-{panel_id}"), title)
                .start_icon(Icon::new(icon))
                .style(ButtonStyle::Transparent)
                .size(ButtonSize::Medium)
                .on_click(on_click),
        )
}

#[cfg(test)]
#[path = "dock_header_tests.rs"]
mod header_tests;

#[cfg(test)]
#[path = "dock_rail_tests.rs"]
mod rail_tests;

#[cfg(test)]
#[path = "dock_collapsed_tests.rs"]
mod collapsed_tests;

#[cfg(test)]
#[path = "dock_rail_keys_tests.rs"]
mod rail_keys_tests;

#[cfg(test)]
#[path = "dock_console_header_tests.rs"]
mod console_header_tests;

#[cfg(test)]
#[path = "dock_rest_hidden_tests.rs"]
mod rest_hidden_tests;
