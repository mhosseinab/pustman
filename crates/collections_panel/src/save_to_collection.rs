//! The "Save to…" picker (PRD §135 "save to collection" for every request kind):
//! what Save opens on a request tab that has no file while a workspace is open. It lists
//! the workspace's collections and folders in tree order; Enter (or Save) writes the
//! request there through the tree's one write queue ([`CollectionsTree::create_item`] —
//! the same create "New Request" runs), and the tab then becomes that file's tab
//! (`request_editor::save`'s [`UntitledSave`] callbacks record the placement and clear
//! the dirty dot). The HTTP and GraphQL tabs both come here: one picker for every kind.
//!
//! Keyboard: Up/Down move the selection, Enter saves, Escape cancels (the modal layer's
//! own Escape), and Tab / Shift-Tab cycle between the list and the buttons without
//! leaving the dialog (the New Collection form's trap, `cycle_focus`). A workspace with
//! no collections shows an empty state with "New collection…" instead of an empty list.
//! The picker closes if its window opens another workspace: its targets belong to the
//! one it was opened over.
//!
//! `Decision:` "New collection…" opens the New Collection form in the picker's place;
//! the Save is not carried over, so once the collection exists the user presses Save
//! again and picks it. Carrying the pending write across two dialogs would need the
//! form to know about it, for a path taken once per workspace.

use std::sync::Arc;

use api_model::ItemId;
use gpui::{
    App, ClickEvent, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    Render, Role, Subscription, UniformListScrollHandle, WeakEntity, Window,
};
use request_editor::save::{UntitledSave, register_untitled_saver};
use ui::actions::{Activate, SelectNext, SelectPrevious};
use ui::components::form_field::cycle_focus;
use ui::prelude::*;
use workspace::{ModalView, Workspace, WorkspaceOpen, WorkspaceOpenEvent};
use workspace_store::ItemBody;

use crate::tree::{CollectionsTree, INDENT_PX, ROW_HEIGHT_PX, TreeRow, container_rows};

/// Test hooks.
pub const SAVE_TO_SELECTOR: &str = "save-to-collection";
pub const SAVE_TO_CONFIRM_SELECTOR: &str = "save-to-confirm";
pub const SAVE_TO_CANCEL_SELECTOR: &str = "save-to-cancel";
pub const SAVE_TO_EMPTY_SELECTOR: &str = "save-to-empty";
pub const SAVE_TO_NEW_COLLECTION_SELECTOR: &str = "save-to-new-collection";

/// The picker's key context: where its Up/Down/Enter are bound.
const SAVE_TO_CONTEXT: &str = "SaveToCollection";

/// How many rows the list shows before it scrolls.
const VISIBLE_ROWS: usize = 8;
/// The dialog's width (the New Collection form's).
const PICKER_WIDTH_PX: f32 = 480.;

/// Register the picker as the app's "Save to…" and bind its keys.
pub(crate) fn init(cx: &mut App) {
    register_untitled_saver(open_save_to, cx);
    cx.bind_keys([
        gpui::KeyBinding::new("up", SelectPrevious, Some(SAVE_TO_CONTEXT)),
        gpui::KeyBinding::new("down", SelectNext, Some(SAVE_TO_CONTEXT)),
        gpui::KeyBinding::new("enter", Activate, Some(SAVE_TO_CONTEXT)),
    ]);
}

/// Open the picker over `window`'s workspace for `save`. A workspace that takes no
/// writes (read-only) says so instead, through the tree's own check.
fn open_save_to(save: UntitledSave, window: &mut Window, cx: &mut App) {
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        return;
    };
    let Some(tree) = crate::new_collection_form::collections_tree(&workspace, cx) else {
        let name = save.request.name().to_string();
        workspace.update(cx, |workspace, cx| {
            workspace.show_toast(
                format!("Could not save {name} — this window has no Collections panel"),
                Severity::Error,
                None,
                cx,
            );
        });
        return;
    };
    if tree
        .update(cx, |tree, cx| tree.writable_root(window, cx))
        .is_none()
    {
        // Reported: the tree said why this workspace takes no new request.
        return;
    }
    let targets = container_rows(&tree.read(cx).snapshot)
        .into_iter()
        .filter_map(Target::of)
        .collect::<Vec<_>>();
    let tree = tree.downgrade();
    let opener = WorkspaceOpen::for_window(workspace.entity_id(), cx);
    workspace.update(cx, |workspace, cx| {
        if workspace
            .modal_layer()
            .active_modal::<SaveToCollectionModal>()
            .is_some()
        {
            return;
        }
        workspace.toggle_modal(window, cx, move |_window, cx| {
            SaveToCollectionModal::new(tree, opener, targets, save, cx)
        });
    });
}

/// One place the request can be saved: a collection or a folder.
#[derive(Clone, Debug, PartialEq)]
struct Target {
    id: ItemId,
    name: SharedString,
    depth: usize,
    is_collection: bool,
}

impl Target {
    fn of(row: TreeRow) -> Option<Self> {
        match row {
            TreeRow::Collection { id, name, .. } => Some(Self {
                id,
                name,
                depth: 0,
                is_collection: true,
            }),
            TreeRow::Folder {
                id, depth, name, ..
            } => Some(Self {
                id,
                name,
                depth,
                is_collection: false,
            }),
            TreeRow::Request { .. } | TreeRow::Problem { .. } => None,
        }
    }
}

/// The "Save <name> to…" dialog.
pub struct SaveToCollectionModal {
    tree: WeakEntity<CollectionsTree>,
    /// The request's name, as the title and messages say it.
    name: SharedString,
    title: SharedString,
    targets: Arc<Vec<Target>>,
    selected: usize,
    scroll: UniformListScrollHandle,
    /// The pending save, taken when the user confirms; dropping it unanswered (Cancel,
    /// Escape) leaves the tab exactly as it was.
    save: Option<UntitledSave>,
    /// The list's focus: where Up/Down/Enter answer.
    focus_handle: FocusHandle,
    cancel_focus: FocusHandle,
    save_focus: FocusHandle,
    new_collection_focus: FocusHandle,
    /// Closes the picker when its window opens another workspace.
    _opener_subscription: Option<Subscription>,
}

impl SaveToCollectionModal {
    fn new(
        tree: WeakEntity<CollectionsTree>,
        opener: Option<Entity<WorkspaceOpen>>,
        targets: Vec<Target>,
        save: UntitledSave,
        cx: &mut Context<Self>,
    ) -> Self {
        let opener_subscription = opener.map(|opener| {
            cx.subscribe(&opener, |_picker, _opener, event, cx| {
                if matches!(event, WorkspaceOpenEvent::Opened { .. }) {
                    cx.emit(DismissEvent);
                }
            })
        });
        let name = SharedString::from(save.request.name().to_string());
        Self {
            tree,
            title: SharedString::from(format!("Save {name} to…")),
            name,
            targets: Arc::new(targets),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            save: Some(save),
            focus_handle: cx.focus_handle().tab_stop(true),
            cancel_focus: cx.focus_handle(),
            save_focus: cx.focus_handle(),
            new_collection_focus: cx.focus_handle(),
            _opener_subscription: opener_subscription,
        }
    }

    /// The dialog's tab order: the list (or the empty state's New collection…), then
    /// Cancel, then Save.
    fn tab_order(&self) -> Vec<FocusHandle> {
        if self.targets.is_empty() {
            vec![self.new_collection_focus.clone(), self.cancel_focus.clone()]
        } else {
            vec![
                self.focus_handle.clone(),
                self.cancel_focus.clone(),
                self.save_focus.clone(),
            ]
        }
    }

    /// Tab and Shift-Tab stay inside the dialog (the module docs).
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if cycle_focus(&self.tab_order(), event, window, cx) {
            cx.stop_propagation();
        }
    }

    /// The selected target's name — what a test or a screen reader reads back.
    pub fn selected_name(&self) -> Option<SharedString> {
        self.targets
            .get(self.selected)
            .map(|target| target.name.clone())
    }

    /// The targets' names, in list order.
    pub fn target_names(&self) -> Vec<SharedString> {
        self.targets
            .iter()
            .map(|target| target.name.clone())
            .collect()
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.targets.len() {
            self.selected = index;
            self.scroll
                .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn select_next(&mut self, _: &SelectNext, _window: &mut Window, cx: &mut Context<Self>) {
        let last = self.targets.len().saturating_sub(1);
        self.select((self.selected + 1).min(last), cx);
    }

    fn select_previous(
        &mut self,
        _: &SelectPrevious,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(self.selected.saturating_sub(1), cx);
    }

    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // Enter on a focused button is that button's click (GPUI synthesizes it); only
        // Enter on the list itself saves (`ContextMenu`'s rule).
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
            return;
        }
        self.confirm(window, cx);
    }

    /// Write the request into the selected target and close.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.targets.get(self.selected).cloned() else {
            return;
        };
        let Some(save) = self.save.take() else {
            return;
        };
        let UntitledSave {
            request,
            queued,
            landed,
        } = save;
        let queued_write = self.tree.update(cx, |tree, cx| {
            tree.create_item(
                Some(target.id),
                ItemBody::Request(request),
                Some(landed),
                window,
                cx,
            )
        });
        match queued_write {
            Ok(true) => queued(cx),
            // Reported: the tree said why nothing was queued.
            Ok(false) => {}
            Err(_) => {
                // The Collections panel went away while the picker was open.
                if let Some(Some(workspace)) = window.root::<Workspace>() {
                    let message = format!(
                        "Could not save {} — the Collections panel is gone",
                        self.name
                    );
                    workspace.update(cx, |workspace, cx| {
                        workspace.show_toast(message, Severity::Error, None, cx);
                    });
                }
            }
        }
        cx.emit(DismissEvent);
    }

    fn cancel(&mut self, _event: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Replace the picker with the New Collection form (the module `Decision:`).
    fn new_collection(&mut self, _event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
        let tree = self.tree.clone();
        window.defer(cx, move |window, cx| {
            if tree
                .update(cx, |tree, cx| tree.open_new_collection_form(window, cx))
                .is_err()
            {
                // Handled: the panel went away with its window.
            }
        });
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let targets = Arc::clone(&self.targets);
        let keys = Arc::clone(&self.targets);
        let selected = self.selected;
        let count = self.targets.len();
        let height = ROW_HEIGHT_PX * f32::from(u16::try_from(count.min(VISIBLE_ROWS)).unwrap_or(1));
        let list = VirtualList::new(
            "save-to-targets",
            count,
            move |index| {
                keys.get(index).map_or_else(
                    || ElementId::from(format!("save-to-fallback-{index}")),
                    |target| ElementId::from(format!("save-to-{}", target.id)),
                )
            },
            cx.processor(move |this, index: usize, _window, cx| {
                let Some(target) = targets.get(index).cloned() else {
                    return div().into_any_element();
                };
                this.render_target(index, &target, index == selected, cx)
            }),
        )
        .track_scroll(self.scroll.clone());
        div()
            .w_full()
            .h(px_to_rems(height))
            .border_1()
            .rounded_sm()
            .border_color(cx.theme().colors().border)
            .child(list)
            .into_any_element()
    }

    fn render_target(
        &self,
        index: usize,
        target: &Target,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let indent = INDENT_PX * f32::from(u16::try_from(target.depth).unwrap_or(u16::MAX));
        let colors = cx.theme().colors();
        h_flex()
            .id(ElementId::from(format!("save-to-row-{}", target.id)))
            .role(Role::ListBoxOption)
            .aria_label(target.name.clone())
            .aria_selected(selected)
            .w_full()
            .min_w_0()
            .h(px_to_rems(ROW_HEIGHT_PX))
            .px(DynamicSpacing::Base04.rems(cx))
            .gap(DynamicSpacing::Base04.rems(cx))
            .items_center()
            .cursor_pointer()
            .when(selected, |row| row.bg(colors.element_selected))
            .when(!selected, |row| {
                row.hover(|row| row.bg(colors.ghost_element_hover))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.select(index, cx);
                // A double click saves there, like a file dialog's.
                if event.click_count() >= 2 {
                    this.confirm(window, cx);
                }
            }))
            // The nesting indent as a spacer, so the row's own padding is the same at
            // every depth.
            .child(div().flex_none().w(px_to_rems(indent)))
            .child(
                Icon::new(if target.is_collection {
                    IconName::Book
                } else {
                    IconName::Folder
                })
                .size(IconSize::Small)
                .color(Color::Muted),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Label::new(target.name.clone())
                        .color(if selected {
                            Color::Accent
                        } else {
                            Color::Default
                        })
                        .truncate(),
                ),
            )
            .into_any_element()
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .debug_selector(|| SAVE_TO_EMPTY_SELECTOR.to_owned())
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(
                Label::new(SharedString::new_static(
                    "This workspace has no collections yet. A request is saved into a collection.",
                ))
                .color(Color::Muted),
            )
            .child(
                div()
                    .debug_selector(|| SAVE_TO_NEW_COLLECTION_SELECTOR.to_owned())
                    .child(
                        Button::new(
                            SAVE_TO_NEW_COLLECTION_SELECTOR,
                            SharedString::new_static("New collection…"),
                        )
                        .style(ButtonStyle::Outlined)
                        .size(ButtonSize::Medium)
                        .start_icon(Icon::new(IconName::Plus))
                        .focus_handle(self.new_collection_focus.clone())
                        .on_click(cx.listener(Self::new_collection)),
                    ),
            )
            .into_any_element()
    }
}

impl Render for SaveToCollectionModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_targets = !self.targets.is_empty();
        let content = if has_targets {
            v_flex()
                .gap(DynamicSpacing::Base04.rems(cx))
                .child(
                    Label::new(SharedString::new_static("Choose a collection or folder"))
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .child(self.render_list(cx))
                .into_any_element()
        } else {
            self.render_empty(cx)
        };
        div()
            .id(SAVE_TO_SELECTOR)
            .debug_selector(|| SAVE_TO_SELECTOR.to_owned())
            .key_context(SAVE_TO_CONTEXT)
            .track_focus(&self.focus_handle)
            .role(Role::Dialog)
            .aria_label(self.title.clone())
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::activate))
            .on_key_down(cx.listener(Self::on_key_down))
            .w(px_to_rems(PICKER_WIDTH_PX))
            .child(
                Modal::new(self.title.clone())
                    .max_width(px_to_rems(PICKER_WIDTH_PX))
                    .content(content)
                    .footer(
                        h_flex()
                            .justify_end()
                            .gap(DynamicSpacing::Base04.rems(cx))
                            .child(
                                div()
                                    .debug_selector(|| SAVE_TO_CANCEL_SELECTOR.to_owned())
                                    .child(
                                        Button::new(
                                            SAVE_TO_CANCEL_SELECTOR,
                                            SharedString::new_static("Cancel"),
                                        )
                                        .style(ButtonStyle::Subtle)
                                        .size(ButtonSize::Medium)
                                        .focus_handle(self.cancel_focus.clone())
                                        .on_click(cx.listener(Self::cancel)),
                                    ),
                            )
                            .when(has_targets, |footer| {
                                footer.child(
                                    div()
                                        .debug_selector(|| SAVE_TO_CONFIRM_SELECTOR.to_owned())
                                        .child(
                                            Button::new(
                                                SAVE_TO_CONFIRM_SELECTOR,
                                                SharedString::new_static("Save"),
                                            )
                                            .style(ButtonStyle::Filled)
                                            .size(ButtonSize::Medium)
                                            .focus_handle(self.save_focus.clone())
                                            .on_click(
                                                cx.listener(|this, _event, window, cx| {
                                                    this.confirm(window, cx);
                                                }),
                                            ),
                                        ),
                                )
                            }),
                    ),
            )
    }
}

impl Focusable for SaveToCollectionModal {
    /// The list holds the keyboard: Up/Down/Enter answer there; Tab reaches the buttons.
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for SaveToCollectionModal {}

impl ModalView for SaveToCollectionModal {}

#[cfg(test)]
#[path = "save_to_collection_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "save_to_collection_focus_tests.rs"]
mod focus_tests;
