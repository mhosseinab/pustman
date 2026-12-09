//! `workspace` — the window shell every Pustman screen lives in (PRD §3): the
//! [`Workspace`] entity with its left [`Dock`] (collections, environments, history), the
//! center [`Pane`] of request items, the bottom [`Dock`] (console) and the [`StatusBar`]
//! (`add_left_item` / `add_right_item`). Zed's `workspace` crate is GPL; these are our own
//! implementations of the shapes in
//! `.agents/skills/rust-gpui-ui-ux/references/gpui-fundamentals.md`, and every color comes
//! from `cx.theme()` so light and dark stay correct.

mod autosave;
mod dock;
mod dock_resize;
mod item;
mod modal_layer;
mod new_menu;
pub mod new_workspace_form;
mod pane;
pub mod pane_splits;
mod pane_tabs;
mod panel;
pub mod read_only;
pub mod recent_workspaces;
mod restore;
mod status_bar;
mod tab_menu;
mod title_bar;
mod toast_layer;
mod welcome;
mod workspace_open;

pub use autosave::Autosave;
pub use dock::{Dock, DockPosition};
pub use dock_resize::{COMPACT_WINDOW_WIDTH_PX, is_compact_window};
pub use item::{AnyViewItem, Item, ItemHandle, SearchSummary, WindowCloseAnswer};
pub use modal_layer::{ModalLayer, ModalPlacement, ModalView};
pub use new_workspace_form::home_folder;
pub use pane::Pane;
pub use pane_splits::PaneSplits;
pub use panel::{Panel, PanelHandle};
pub use restore::{ItemFactory, Restore, SAVE_DEBOUNCE};
pub use status_bar::StatusBar;
pub use title_bar::{OpenApplicationMenu, TitleBar, install_app_menus, use_native_menu_bar};
pub use toast_layer::{TOAST_DURATION, ToastAction, ToastHandler};
pub use welcome::Welcome;
pub use welcome::home_relative;
pub use welcome::{WelcomeCard, set_welcome_card};
pub use workspace_open::{OpenedWorkspace, WorkspaceOpen, WorkspaceOpenEvent, action_window};

use gpui::{
    App, Context, Decorations, Entity, EntityId, FocusHandle, Focusable, ParentElement, Render,
    Subscription, WeakEntity, Window,
};
use pustman_actions::tabs::{CloseAllTabs, CloseOtherTabs, CloseTabsToTheRight, TogglePinTab};
use pustman_actions::workspace::{
    CloseTab, NewRequest, NewTab, NextTab, PreviousTab, ToggleConsole, ToggleSidebar,
};
use tab_menu::CloseScope;
use ui::prelude::*;

/// The key context the workspace answers the keyboard in; `assets/keymaps/` binds the
/// workspace-level commands (ToggleSidebar, ToggleConsole, …) against it.
pub const WORKSPACE_CONTEXT: &str = "Workspace";

// `CloseWindow` is also dispatched by the title-bar Close control (`title_bar`), so every
// close — the platform's and the app's own — lands on `Workspace::close_window` and its
// save-then-close flush.
pub use pustman_actions::window::CloseWindow;
use pustman_actions::window::{FocusNext, FocusPrevious};

/// The window shell (PRD §3): docks at the left and bottom edges, the center pane
/// between them, and the status bar along the bottom.
pub struct Workspace {
    focus_handle: FocusHandle,
    left_dock: Entity<Dock>,
    bottom_dock: Entity<Dock>,
    center_pane: Entity<Pane>,
    status_bar: Entity<StatusBar>,
    title_bar: Entity<TitleBar>,
    toasts: Entity<ui::Toasts>,
    modal_layer: ModalLayer,
    /// The subscriptions that keep this window's state in step with the world outside —
    /// the read-only watch on its [`crate::workspace_open::WorkspaceOpen`] today. Dropped
    /// with the workspace, so no watch outlives its window.
    _subscriptions: Vec<Subscription>,
    /// The window's tab restore, once [`crate::Restore::attach`] hands it over: closing
    /// the window — including the title-bar Close control this shell draws itself —
    /// flushes its pending save through it before the window goes.
    restore: Option<WeakEntity<Restore>>,
    /// The read-only save refusal on screen, if any: a second press replaces it rather
    /// than stacking another copy.
    read_only_toast: Option<usize>,
}

impl Workspace {
    /// A fresh workspace: both docks open (REQ-UI-01/04), an empty center pane and an
    /// empty status bar waiting for `add_left_item` / `add_right_item`.
    ///
    /// Contract: a new [`Workspace`] takes keyboard focus in its window, so the shell
    /// shortcuts (`ToggleSidebar`, `ToggleConsole`, …) work before any click.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let workspace_id = cx.entity_id();
        let title_bar_focus = focus_handle.clone();
        // The `system` theme follows the desktop live: the window reports each light/dark
        // switch, and the theme store redraws everything observing it.
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            if cx.has_global::<theme::ThemeStore>() {
                theme::ThemeStore::set_system_appearance(cx, window.appearance().into());
            }
        });
        Self {
            focus_handle,
            left_dock: cx.new(|cx| Dock::new(DockPosition::Left, cx)),
            bottom_dock: cx.new(|cx| Dock::new(DockPosition::Bottom, cx)),
            center_pane: cx.new(Pane::new),
            status_bar: cx.new(StatusBar::new),
            title_bar: cx.new(|cx| TitleBar::new(workspace_id, title_bar_focus, cx)),
            toasts: cx.new(Toasts::new),
            modal_layer: ModalLayer::default(),
            _subscriptions: vec![appearance],
            restore: None,
            read_only_toast: None,
        }
    }

    /// Hand this window's [`Restore`] to the shell, so [`Self::close_window`] runs its
    /// save-then-close flush before the window goes.
    pub(crate) fn set_restore(&mut self, restore: WeakEntity<Restore>) {
        self.restore = Some(restore);
    }

    /// The left dock: collections, environments and history (REQ-UI-01).
    pub fn left_dock(&self) -> &Entity<Dock> {
        &self.left_dock
    }

    /// The bottom dock: the console (REQ-UI-04).
    pub fn bottom_dock(&self) -> &Entity<Dock> {
        &self.bottom_dock
    }

    /// The center pane of open request items (REQ-UI-02).
    pub fn center_pane(&self) -> &Entity<Pane> {
        &self.center_pane
    }

    /// The status bar along the bottom edge.
    pub fn status_bar(&self) -> &Entity<StatusBar> {
        &self.status_bar
    }

    /// Show or hide the left dock (REQ-UI-01); the bottom dock is untouched.
    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _window: &mut Window, cx: &mut Context<Self>) {
        self.left_dock.update(cx, |dock, cx| dock.toggle(cx));
        cx.notify();
    }

    /// Show or hide the console in the bottom dock (REQ-UI-04); the left dock is untouched.
    fn toggle_console(&mut self, _: &ToggleConsole, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom_dock
            .update(cx, |dock, cx| dock.toggle_in(window, cx));
        cx.notify();
    }

    /// Open a new tab in the center pane (REQ-UI-02). A tab is a request, so in the app
    /// this hands over to whichever crate answers `NewRequest` (`request_editor`, which
    /// this crate cannot depend on); without one, the pane opens a Welcome tab.
    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if cx.is_action_available(&NewRequest) {
            window.dispatch_action(Box::new(NewRequest), cx);
        } else {
            self.center_pane.update(cx, |pane, cx| pane.new_tab(cx));
        }
    }

    /// Close the active tab in the center pane (REQ-UI-02) — after its item had its say
    /// ([`crate::Item::can_close`]).
    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.center_pane
            .update(cx, |pane, cx| pane.request_close_active_tab(window, cx));
    }

    /// Close every tab but the active one in the center pane.
    fn close_other_tabs(
        &mut self,
        _: &CloseOtherTabs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_around_active(CloseScope::Others, window, cx);
    }

    /// Close the tabs right of the active one in the center pane.
    fn close_tabs_to_the_right(
        &mut self,
        _: &CloseTabsToTheRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_around_active(CloseScope::ToTheRight, window, cx);
    }

    /// Close every tab in the center pane.
    fn close_all_tabs(&mut self, _: &CloseAllTabs, window: &mut Window, cx: &mut Context<Self>) {
        self.close_around_active(CloseScope::All, window, cx);
    }

    /// Pin the active tab in the center pane, or unpin it.
    fn toggle_pin_tab(&mut self, _: &TogglePinTab, _window: &mut Window, cx: &mut Context<Self>) {
        self.center_pane.update(cx, |pane, cx| {
            if let Some(entity_id) = pane.active_item().map(|item| item.entity_id()) {
                let pinned = pane.is_pinned(entity_id);
                pane.set_pinned(entity_id, !pinned, cx);
            }
        });
    }

    fn close_around_active(
        &mut self,
        scope: CloseScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.center_pane.update(cx, |pane, cx| {
            if let Some(entity_id) = pane.active_item().map(|item| item.entity_id()) {
                pane.close_tabs(entity_id, scope, window, cx);
            }
        });
    }

    /// Activate the next tab in the center pane (REQ-UI-02).
    fn next_tab(&mut self, _: &NextTab, _window: &mut Window, cx: &mut Context<Self>) {
        self.center_pane
            .update(cx, |pane, cx| pane.activate_next_tab(cx));
    }

    /// Activate the previous tab in the center pane (REQ-UI-02).
    fn previous_tab(&mut self, _: &PreviousTab, _window: &mut Window, cx: &mut Context<Self>) {
        self.center_pane
            .update(cx, |pane, cx| pane.activate_previous_tab(cx));
    }

    /// Tab: GPUI does not walk tab stops by itself, so the window root answers it.
    /// Deeper key contexts and key-down listeners that handle Tab still win.
    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_layer.move_focus(true, window, cx);
    }

    /// Shift-Tab: the reverse of [`Self::focus_next`].
    fn focus_previous(&mut self, _: &FocusPrevious, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_layer.move_focus(false, window, cx);
    }

    /// Alt+letter: open the title bar's menu with that access letter. Answered here, on
    /// the root every focused element sits under; the bar is a sibling of the content.
    fn open_application_menu(
        &mut self,
        action: &OpenApplicationMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.title_bar.update(cx, |title_bar, cx| {
            title_bar.open_menu_by_mnemonic(&action.mnemonic, window, cx);
        });
    }

    /// Tell the title bar what has the keyboard (see `TitleBar::note_content_focus`).
    fn note_content_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.title_bar.update(cx, |title_bar, cx| {
            title_bar.note_content_focus(window, cx);
        });
    }

    /// Close the window: the title-bar Close control and any close command land here, so
    /// the app's own close button runs the same save-then-close flush a platform close
    /// takes. The flush decides how the close ends — it removes the window
    /// once its write landed, and keeps it open with its drafts when the write failed.
    fn close_window(&mut self, _: &CloseWindow, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = cx.entity();
        // Deferred: the flush reads this workspace, and GPUI leases the entity for the
        // duration of this update — a re-entrant read would panic.
        window.defer(cx, move |window, cx| {
            if close_window_asking(&workspace, Vec::new(), window, cx) {
                window.remove_window();
            }
        });
    }
}

/// Close `workspace`'s window — both close paths (the platform's and
/// [`Workspace::close_window`]) land here. First every dirty session-only tab — one the
/// restore does not bring back, so its changes would be lost with the window — is
/// brought to the front and asked ([`crate::Item::ask_before_window_close`]: Save,
/// Discard or Cancel), one at a time; `answered` are those already asked in this close.
/// A Cancel, or a save that fails, keeps the window open. Then the restore's flush
/// ([`Restore::flush_on_close`]) runs. Returns whether the window may close right
/// away; `false` means an answer or a write finishes the close later.
pub(crate) fn close_window_asking(
    workspace: &Entity<Workspace>,
    mut answered: Vec<EntityId>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let pane = workspace.read(cx).center_pane().clone();
    let dirty = pane.read(cx).items().find_map(|item| {
        let entity_id = item.entity_id();
        (item.is_dirty(cx) && item.persistent_id(cx).is_none() && !answered.contains(&entity_id))
            .then_some(entity_id)
    });
    if let Some(entity_id) = dirty {
        answered.push(entity_id);
        let weak_workspace = workspace.downgrade();
        let window_handle = window.window_handle();
        let answer: WindowCloseAnswer = Box::new(move |close, cx| {
            if !close {
                return;
            }
            // Deferred: the item answers from inside its own update, and the next round
            // reads every tab, that one included.
            cx.defer(move |cx| {
                let resumed = window_handle.update(cx, |_root, window, cx| {
                    if let Some(workspace) = weak_workspace.upgrade()
                        && close_window_asking(&workspace, answered, window, cx)
                    {
                        window.remove_window();
                    }
                });
                if resumed.is_err() {
                    // Handled: the window is already gone; there is nothing left to close.
                }
            });
        });
        pane.update(cx, |pane, cx| {
            pane.activate_item(entity_id, cx);
            pane.ask_before_window_close(entity_id, answer, window, cx);
        });
        return false;
    }
    workspace
        .read(cx)
        .restore
        .clone()
        .and_then(|restore| {
            restore
                .update(cx, |restore, cx| restore.flush_on_close(window, cx))
                .ok()
        })
        .unwrap_or(true)
}

impl Focusable for Workspace {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let decorations = window.window_decorations();
        let shell = v_flex()
            .id("workspace")
            .size_full()
            // The two overlays at the end position themselves against the root.
            .relative()
            .key_context(WORKSPACE_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_console))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::close_other_tabs))
            .on_action(cx.listener(Self::close_tabs_to_the_right))
            .on_action(cx.listener(Self::close_all_tabs))
            .on_action(cx.listener(Self::toggle_pin_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_all))
            .on_action(cx.listener(Self::close_window))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_previous))
            .on_action(cx.listener(Self::open_application_menu))
            // Before any key or press can move the keyboard into the title bar, the bar
            // learns the user's working context — what its menus act on.
            .capture_key_down(cx.listener(|workspace, _event, window, cx| {
                workspace.note_content_focus(window, cx);
            }))
            .capture_any_mouse_down(cx.listener(|workspace, _event, window, cx| {
                workspace.note_content_focus(window, cx);
            }))
            .bg(cx.theme().colors().background)
            // Any text without its own colour inherits the theme's, never GPUI's black
            // default (unreadable on the dark theme).
            .text_color(cx.theme().colors().text)
            // Every window has the app's title bar (menus, switcher, search); it carries
            // the window controls only when the frame is the app's to draw.
            .child(self.title_bar.clone())
            // The read-only banner states the workspace's one caveat at the top of the
            // shell (REQ-WSP-04), above the docks where the user looks for it.
            .children(read_only::is_read_only(cx).then(read_only::banner))
            // The docks and the pane share the rows above the console.
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    // Drawn open or closed: a hidden sidebar keeps its icon rail.
                    .child(self.left_dock.clone())
                    .child(self.center_pane.clone()),
            )
            .children(
                self.bottom_dock
                    .read(cx)
                    .is_open()
                    .then(|| self.bottom_dock.clone()),
            )
            .child(self.status_bar.clone())
            // Toasts float bottom-right above the status bar; the modal layer covers all.
            .child(self.toasts_overlay(cx))
            .child(self.modal_overlay(cx));
        match decorations {
            Decorations::Server => shell.into_any_element(),
            Decorations::Client { tiling } => title_bar::client_frame(tiling, shell, window, cx),
        }
    }
}

/// The window an app-level opener acts on: the active one, else the first open window.
/// Without a window manager (Xvfb, the design harness) or before the first activation no
/// window is active, and an opener that required one would drop the user's keypress.
pub fn target_window(cx: &App) -> Option<gpui::AnyWindowHandle> {
    cx.active_window().or_else(|| cx.windows().first().copied())
}

/// Wire the workspace crate into the app's init order.
///
/// Decision: [`ToggleSidebar`] and [`ToggleConsole`] are answered by element-level
/// `.on_action` listeners on the [`Workspace`] root ([`WORKSPACE_CONTEXT`]), which is
/// where GPUI delivers actions — there is no global action registry to register into and
/// no keys to bind here (`pustman_actions` owns the keymaps). The tab actions
/// (`NewTab`/`CloseTab`/`NextTab`/`PreviousTab`) dispatch the same way: the listeners on
/// the root delegate one line each to the `Pane` methods in `pane_tabs`. The hook stays
/// because the init order calls every UI crate's `init`, and panel registration (a later
/// step) grows it.
pub fn init(cx: &mut App) {
    workspace_open::init(cx);
    read_only::init(cx);
    recent_workspaces::init(cx);
    title_bar::init(cx);
    dock::init(cx);
    tab_menu::init(cx);
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "save_debounce_tests.rs"]
mod save_debounce_tests;

#[cfg(test)]
#[path = "workspace_open_race_tests.rs"]
mod workspace_open_race_tests;
