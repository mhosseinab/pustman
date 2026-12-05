//! The right-click menu every [`crate::TextInput`] and [`crate::TextArea`] opens: Undo,
//! Redo, Cut, Copy, Paste and Select All, each showing its key binding and dispatching
//! the very action that binding does — the menu holds no editing logic of its own.
//!
//! `Decision:` the menu lives here, in `text_input`, because `text_input` already
//! depends on `ui` (for [`ContextMenu`]) and the widgets own the selection, the undo
//! history and the masking the entries' enabled states read; `ui` cannot know about
//! text fields without a dependency cycle. A host adds entries of its own after the
//! standard ones through a [`MenuExtension`] (the request URL bar's cURL and URL
//! entries) instead of wrapping the widget.

use std::rc::Rc;

use gpui::{
    Action, AnyElement, App, Bounds, Entity, FocusHandle, Focusable, Pixels, Point, Subscription,
    Window, actions, anchored, deferred, point,
};
use ui::components::context_menu::ContextMenuEvent;
use ui::components::key_binding::keymap_binding_text;
use ui::prelude::*;

use crate::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

actions!(
    text_input,
    [
        /// Opens the field's context menu at the caret (Shift-F10, the menu key).
        OpenContextMenu,
    ]
);

pub const UNDO_ENTRY: &str = "Undo";
pub const REDO_ENTRY: &str = "Redo";
pub const CUT_ENTRY: &str = "Cut";
pub const COPY_ENTRY: &str = "Copy";
pub const PASTE_ENTRY: &str = "Paste";
pub const SELECT_ALL_ENTRY: &str = "Select All";

/// The field's text and selection when the menu opened — handed to a
/// [`MenuExtension`], which runs while the field itself is mid-update and cannot read it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldSnapshot {
    pub text: String,
    pub selected_text: String,
}

/// Entries a host appends after the standard ones. It runs each time the menu opens,
/// with the field's focus handle — the handle its entries dispatch on.
pub type MenuExtension =
    Rc<dyn Fn(ContextMenu, &FieldSnapshot, &FocusHandle, &mut Window, &mut App) -> ContextMenu>;

/// What the standard entries can do right now; read from the field when the menu opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldMenuState {
    pub can_undo: bool,
    pub can_redo: bool,
    pub has_selection: bool,
    pub read_only: bool,
    /// A masked field showing masks: its value must not leave through Copy or Cut.
    pub masked: bool,
}

/// An open menu and where it floats (window coordinates).
pub struct OpenFieldMenu {
    menu: Entity<ContextMenu>,
    position: Point<Pixels>,
    _subscriptions: [Subscription; 2],
}

impl OpenFieldMenu {
    pub fn menu(&self) -> &Entity<ContextMenu> {
        &self.menu
    }
}

/// A widget that hosts a field menu.
pub trait HostsFieldMenu: Focusable + Sized + 'static {
    fn field_menu_slot(&mut self) -> &mut Option<OpenFieldMenu>;
}

/// The standard entries, then the host's.
fn build_menu(
    state: FieldMenuState,
    field: &FocusHandle,
    extension: Option<(&MenuExtension, &FieldSnapshot)>,
    window: &mut Window,
    cx: &mut Context<ContextMenu>,
) -> ContextMenu {
    let clipboard_has_text = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .is_some_and(|text| !text.is_empty());
    let editable = !state.read_only;
    let menu = ContextMenu::new(cx);
    let menu = entry(
        menu,
        UNDO_ENTRY,
        Undo,
        editable && state.can_undo,
        field,
        cx,
    );
    let menu = entry(
        menu,
        REDO_ENTRY,
        Redo,
        editable && state.can_redo,
        field,
        cx,
    );
    let menu = menu.separator();
    let can_take = state.has_selection && !state.masked;
    let menu = entry(menu, CUT_ENTRY, Cut, editable && can_take, field, cx);
    let menu = entry(menu, COPY_ENTRY, Copy, can_take, field, cx);
    let menu = entry(
        menu,
        PASTE_ENTRY,
        Paste,
        editable && clipboard_has_text,
        field,
        cx,
    );
    let menu = menu.separator();
    let menu = entry(menu, SELECT_ALL_ENTRY, SelectAll, true, field, cx);
    match extension {
        Some((extension, snapshot)) => extension(menu, snapshot, field, window, cx),
        None => menu,
    }
}

/// One entry that dispatches `action` on the field — exactly what its key binding
/// does — shown with that binding as its hint.
pub fn entry<A: Action + Clone>(
    menu: ContextMenu,
    label: &'static str,
    action: A,
    enabled: bool,
    field: &FocusHandle,
    cx: &App,
) -> ContextMenu {
    let hint = keymap_binding_text(&action, cx);
    let menu = if enabled {
        let field = field.clone();
        menu.entry(label, move |_, window, cx| {
            field.dispatch_action(&action, window, cx);
        })
    } else {
        menu.disabled_entry(label)
    };
    match hint {
        Some(hint) => menu.hint(hint),
        None => menu,
    }
}

/// Open the menu at `position` and give it the keyboard. Running an entry or Escape
/// hands focus back to the field; a press elsewhere or a lost focus leaves it where it
/// went.
pub fn open<V: HostsFieldMenu>(
    host: &mut V,
    state: FieldMenuState,
    extension: Option<(MenuExtension, FieldSnapshot)>,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let field = host.focus_handle(cx);
    let menu = cx.new(|cx| {
        build_menu(
            state,
            &field,
            extension
                .as_ref()
                .map(|(extension, snapshot)| (extension, snapshot)),
            window,
            cx,
        )
    });
    let menu_focus = menu.read(cx).focus_handle(cx);
    let dismissed = cx.subscribe_in(&menu, window, {
        let menu_focus = menu_focus.clone();
        move |host: &mut V, _, event: &ContextMenuEvent, window, cx| {
            if *event != ContextMenuEvent::Dismissed {
                return;
            }
            // Only while the menu still holds the keyboard: an entry may have moved it
            // (a cURL import rebuilds the URL bar and focuses the new one).
            if menu_focus.contains_focused(window, cx) {
                let field = host.focus_handle(cx);
                window.focus(&field, cx);
            }
            close(host, cx);
        }
    });
    let focus_out = cx.on_focus_out(&menu_focus, window, |host: &mut V, _, _, cx| {
        close(host, cx);
    });
    menu.update(cx, |menu, cx| menu.focus(window, cx));
    *host.field_menu_slot() = Some(OpenFieldMenu {
        menu,
        position,
        _subscriptions: [dismissed, focus_out],
    });
    cx.notify();
}

fn close<V: HostsFieldMenu>(host: &mut V, cx: &mut Context<V>) {
    if host.field_menu_slot().take().is_some() {
        cx.notify();
    }
}

/// Where the keyboard opens the menu: under the caret, else under the field's top-left
/// corner, else at the pointer.
pub fn keyboard_position(
    caret: Option<Bounds<Pixels>>,
    field: Option<Bounds<Pixels>>,
    window: &Window,
) -> Point<Pixels> {
    caret
        .or(field)
        .map(|bounds| point(bounds.left(), bounds.bottom()))
        .unwrap_or_else(|| window.mouse_position())
}

/// The open menu floating at its position, over everything and inside the window.
pub fn overlay(open: &Option<OpenFieldMenu>, cx: &App) -> Option<AnyElement> {
    let open = open.as_ref()?;
    Some(
        deferred(
            anchored()
                .position(open.position)
                .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                .child(open.menu.clone()),
        )
        .with_priority(1)
        .into_any_element(),
    )
}
