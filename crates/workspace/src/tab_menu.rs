//! The right-click menu on a center-pane tab: Close, Close Other Tabs, Close Tabs
//! to the Right and Close All Tabs — the platform-standard wording. Every entry goes
//! through the pane's one per-tab close path ([`crate::Item::can_close`]), so an
//! unsaved-changes prompt or a live session behaves exactly as when one tab closes.
//!
//! A bulk close walks its tabs in order. A tab whose item takes the close over (it asks
//! Save / Discard / Cancel) parks the rest in [`BulkClose`]: once the item closes its own
//! tab the walk resumes; if the user cancels, the tab never closes and the remaining tabs
//! stay open. Any later close gesture drops the parked walk.
//!
//! The menu goes away on Escape, when an entry runs, on a press outside it, when it loses
//! the keyboard and when the window stops being the active one.

use gpui::{
    AnyWindowHandle, App, Context, Entity, EntityId, FocusHandle, Focusable, MouseDownEvent,
    Pixels, Point, Subscription, Window, anchored, deferred,
};
use pustman_actions::workspace::CloseTab;
use ui::components::context_menu::ContextMenuEvent;
use ui::keymap_binding_text;
use ui::prelude::*;

use crate::Pane;

/// The key context around the pane's tab strip: `Shift-F10` and the context-menu key
/// open the active tab's menu from the focused strip.
pub(crate) const TAB_STRIP_CONTEXT: &str = "PaneTabStrip";

/// Test hook: the wrapper around the open tab menu.
pub const TAB_MENU_SELECTOR: &str = "pane-tab-menu";

pub(crate) const CLOSE_ENTRY: &str = "Close";
pub(crate) const CLOSE_OTHERS_ENTRY: &str = "Close Other Tabs";
pub(crate) const CLOSE_RIGHT_ENTRY: &str = "Close Tabs to the Right";
pub(crate) const CLOSE_ALL_ENTRY: &str = "Close All Tabs";
pub(crate) const PIN_ENTRY: &str = "Pin Tab";
pub(crate) const UNPIN_ENTRY: &str = "Unpin Tab";

gpui::actions!(
    pane,
    [
        /// Opens the active tab's context menu — the keyboard twin of a right-click.
        ShowTabMenu,
    ]
);

/// Bind the menu's keyboard openers against the tab strip.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("shift-f10", ShowTabMenu, Some(TAB_STRIP_CONTEXT)),
        gpui::KeyBinding::new("menu", ShowTabMenu, Some(TAB_STRIP_CONTEXT)),
    ]);
}

/// Which tabs a bulk close takes, relative to one tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseScope {
    Others,
    ToTheRight,
    All,
}

/// The open tab menu and what dismisses it.
pub(crate) struct TabMenu {
    menu: Entity<ContextMenu>,
    position: Point<Pixels>,
    previous_focus: Option<FocusHandle>,
    _subscriptions: [Subscription; 3],
}

/// A bulk close parked on one tab's prompt.
pub(crate) struct BulkClose {
    awaiting: EntityId,
    rest: Vec<EntityId>,
    window: AnyWindowHandle,
}

impl Pane {
    /// The unpinned tabs `scope` takes around `entity_id`, in tab order. Pinned tabs never
    /// close (the pane's own rule), so they are never targets.
    pub(crate) fn close_targets(&self, entity_id: EntityId, scope: CloseScope) -> Vec<EntityId> {
        let Some(position) = self
            .tabs
            .iter()
            .position(|tab| tab.handle.entity_id() == entity_id)
        else {
            return Vec::new();
        };
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| !tab.pinned)
            .filter(|(index, tab)| match scope {
                CloseScope::Others => tab.handle.entity_id() != entity_id,
                CloseScope::ToTheRight => *index > position,
                CloseScope::All => true,
            })
            .map(|(_, tab)| tab.handle.entity_id())
            .collect()
    }

    /// Close the tabs `scope` takes around `entity_id`, each through the per-tab close path.
    pub(crate) fn close_tabs(
        &mut self,
        entity_id: EntityId,
        scope: CloseScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_bulk_close = None;
        let targets = self.close_targets(entity_id, scope);
        self.run_bulk_close(targets, window, cx);
    }

    fn run_bulk_close(
        &mut self,
        targets: Vec<EntityId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut queue = targets.into_iter();
        while let Some(entity_id) = queue.next() {
            let Some(tab) = self
                .tabs
                .iter()
                .find(|tab| tab.handle.entity_id() == entity_id)
            else {
                continue;
            };
            if tab.pinned {
                continue;
            }
            if tab.handle.request_close(window, cx) {
                self.close_tab(entity_id, cx);
            } else {
                self.pending_bulk_close = Some(BulkClose {
                    awaiting: entity_id,
                    rest: queue.collect(),
                    window: window.window_handle(),
                });
                return;
            }
        }
    }

    /// `entity_id` just closed: if a bulk close was waiting on it, carry on — deferred,
    /// because the item closes its tab from inside its own prompt's update.
    pub(crate) fn resume_bulk_close_after(&mut self, entity_id: EntityId, cx: &mut Context<Self>) {
        if self
            .pending_bulk_close
            .as_ref()
            .is_none_or(|pending| pending.awaiting != entity_id)
        {
            return;
        }
        let Some(pending) = self.pending_bulk_close.take() else {
            return;
        };
        let pane = cx.weak_entity();
        cx.defer(move |cx| {
            let resumed = pending.window.update(cx, |_, window, cx| {
                pane.update(cx, |pane, cx| pane.run_bulk_close(pending.rest, window, cx))
            });
            if !matches!(resumed, Ok(Ok(()))) {
                // Handled: the window or pane closed meanwhile, taking the tabs with it.
            }
        });
    }

    /// Open the tab menu for `entity_id` at `position` (window coordinates) and give it the
    /// keyboard.
    pub(crate) fn open_tab_menu(
        &mut self,
        entity_id: EntityId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.handle.entity_id() == entity_id)
        else {
            return;
        };
        let pinned = tab.pinned;
        let has_others = !self.close_targets(entity_id, CloseScope::Others).is_empty();
        let has_right = !self
            .close_targets(entity_id, CloseScope::ToTheRight)
            .is_empty();
        let has_any = !self.close_targets(entity_id, CloseScope::All).is_empty();
        let pane = cx.weak_entity();
        let previous_focus = window.focused(cx);
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(cx).owner_handles_outside_press();
            menu = if pinned {
                menu.disabled_entry(CLOSE_ENTRY)
            } else {
                let pane = pane.clone();
                menu.entry(CLOSE_ENTRY, move |_event, window, cx| {
                    if let Err(_released) =
                        pane.update(cx, |pane, cx| pane.request_close_tab(entity_id, window, cx))
                    {
                        // Handled: the pane is gone; nothing to close.
                    }
                })
            };
            if let Some(keys) = keymap_binding_text(&CloseTab, cx) {
                menu = menu.hint(keys);
            }
            for (label, scope, enabled) in [
                (CLOSE_OTHERS_ENTRY, CloseScope::Others, has_others),
                (CLOSE_RIGHT_ENTRY, CloseScope::ToTheRight, has_right),
                (CLOSE_ALL_ENTRY, CloseScope::All, has_any),
            ] {
                menu = if enabled {
                    let pane = pane.clone();
                    menu.entry(label, move |_event, window, cx| {
                        if let Err(_released) = pane
                            .update(cx, |pane, cx| pane.close_tabs(entity_id, scope, window, cx))
                        {
                            // Handled: the pane is gone; nothing to close.
                        }
                    })
                } else {
                    menu.disabled_entry(label)
                };
            }
            let pane = pane.clone();
            menu.separator().entry(
                if pinned { UNPIN_ENTRY } else { PIN_ENTRY },
                move |_event, _window, cx| {
                    if let Err(_released) =
                        pane.update(cx, |pane, cx| pane.set_pinned(entity_id, !pinned, cx))
                    {
                        // Handled: the pane is gone; nothing to pin.
                    }
                },
            )
        });
        let dismissed = cx.subscribe_in(&menu, window, |pane, _menu, event, window, cx| {
            if *event == ContextMenuEvent::Dismissed {
                pane.dismiss_tab_menu(true, window, cx);
            }
        });
        let menu_focus = menu.read(cx).focus_handle(cx);
        let focus_out = cx.on_focus_out(&menu_focus, window, |pane, _event, window, cx| {
            pane.dismiss_tab_menu(false, window, cx);
        });
        let deactivated = cx.observe_window_activation(window, |pane, window, cx| {
            if !window.is_window_active() {
                pane.dismiss_tab_menu(false, window, cx);
            }
        });
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.tab_menu = Some(TabMenu {
            menu,
            position,
            previous_focus,
            _subscriptions: [dismissed, focus_out, deactivated],
        });
        cx.notify();
    }

    /// `Shift-F10` / the context-menu key on the focused strip: the active tab's menu.
    pub(crate) fn show_tab_menu(
        &mut self,
        _: &ShowTabMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(entity_id) = self.active_id {
            self.open_tab_menu(entity_id, window.mouse_position(), window, cx);
        }
    }

    /// Whether the tab menu is showing.
    pub fn is_tab_menu_open(&self) -> bool {
        self.tab_menu.is_some()
    }

    /// Close the menu. `restore_focus`: hand the keyboard back to where it was (Escape or
    /// an entry); a press outside or a lost focus already put it somewhere new.
    fn dismiss_tab_menu(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.tab_menu.take() else {
            return;
        };
        if restore_focus && let Some(previous) = menu.previous_focus {
            window.focus(&previous, cx);
        }
        cx.notify();
    }

    /// The open menu, floating at its press position.
    pub(crate) fn tab_menu_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.tab_menu.as_ref()?;
        Some(
            deferred(
                anchored()
                    .anchor(gpui::Anchor::TopLeft)
                    .position(open.position)
                    .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                    .child(
                        div()
                            .id(TAB_MENU_SELECTOR)
                            .debug_selector(|| TAB_MENU_SELECTOR.to_owned())
                            .on_mouse_down_out(cx.listener(
                                |pane, _event: &MouseDownEvent, window, cx| {
                                    pane.dismiss_tab_menu(false, window, cx);
                                },
                            ))
                            .child(open.menu.clone()),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
#[path = "tab_menu_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tab_menu_pin_tests.rs"]
mod pin_tests;
