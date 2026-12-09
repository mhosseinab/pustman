//! Rename and delete an environment from the sidebar's Environments view.
//!
//! Each row has an action menu — right-click, or `Shift-F10` while the row has focus —
//! with Rename (`F2`) and Delete (`Delete`). Rename turns the row's name into an inline
//! field, the collections tree's rename gesture: Enter writes it, Escape or a
//! click away drops it, and an empty name or one another environment already has is
//! refused inline under the field. Delete asks first in a [`Modal`] that names the
//! environment.
//!
//! `Decision:` page 06 has no row-menu, rename or delete-confirm board, so the menu is
//! the collections tree's row menu (`ui::ContextMenu`, Rename with its `F2` hint, Delete
//! in the danger colour) and the rename field is the tree's 28 px field box.
//!
//! `Decision:` a rename re-reads the environment from disk and writes it through
//! [`workspace_store::save_item`], which keeps its id and moves its file to the new
//! slug; the selection is keyed by that id, so the active environment stays active.
//! The workspace is then re-read into its [`WorkspaceOpen`] snapshot, which is how the
//! app's scope wire learns the new name for every open request tab. An open variables tab
//! on the environment takes the new name and file in place (`EnvEditor::follow_rename`).
//!
//! `Decision:` a delete removes, in order, the environment's file, then its local values
//! (`storage`) and then its secret values (the keychain) — each only under this
//! workspace's key and this environment's scope id, so a same-named variable in another
//! environment or another workspace is never touched. The file goes first: if it cannot
//! be removed nothing else is, and the environment stays whole. Every part that fails is
//! named in the message; the parts that landed are said too.
//!
//! `Decision:` names are compared trimmed and case-insensitively when checking for a
//! duplicate: "staging" beside "Staging" is the same place to a reader, and their
//! file slugs would collide.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{ItemId, VariableKind};
use gpui::{
    Anchor, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Pixels,
    Point, Subscription, WeakEntity, Window, anchored, deferred,
};
use secrets::{SecretError, SecretKey, SecretStore};
use storage::LocalStore;
use text_input::input::SelectAll;
use text_input::{TextInput, TextInputEvent};
use ui::components::context_menu::ContextMenuEvent;
use ui::prelude::*;
use workspace::{ModalView, Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

use super::{ENVIRONMENTS_DIR, EnvironmentsPanel};
use crate::selector::{SelectorInputs, select_environment};
use crate::{env_editor, secret_values};

/// The key context a focused environment row answers its own keys in.
pub(crate) const ENVIRONMENT_ROW_CONTEXT: &str = "EnvironmentRow";

/// The row menu's entries, as they read in the menu.
pub(crate) const RENAME_ENTRY: &str = "Rename";
pub(crate) const DELETE_ENTRY: &str = "Delete";
const RENAME_HINT: &str = "F2";
const DELETE_HINT: &str = "Del";

/// Why both entries are off on a read-only workspace: the hint the disabled entries carry.
pub(crate) const READ_ONLY_HINT: &str = "Read-only workspace";

/// The confirm dialog's buttons: element ids and test selectors.
pub(crate) const DELETE_CANCEL_ID: &str = "environment-delete-cancel";
pub(crate) const DELETE_CONFIRM_ID: &str = "environment-delete-confirm";

/// The inline refusals under the rename field.
pub(crate) const EMPTY_NAME_MESSAGE: &str = "An environment needs a name.";

gpui::actions!(
    environments_panel,
    [
        /// Renames the focused environment in place.
        RenameEnvironment,
        /// Deletes the focused environment, behind a confirm dialog.
        DeleteEnvironment,
        /// Opens the focused environment's action menu — the keyboard twin of a
        /// right-click.
        ShowEnvironmentActions,
        /// Backs out of the inline rename without writing it.
        CancelRename,
    ]
);

/// Bind the row keys once per app.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("f2", RenameEnvironment, Some(ENVIRONMENT_ROW_CONTEXT)),
        gpui::KeyBinding::new("delete", DeleteEnvironment, Some(ENVIRONMENT_ROW_CONTEXT)),
        gpui::KeyBinding::new(
            "shift-f10",
            ShowEnvironmentActions,
            Some(ENVIRONMENT_ROW_CONTEXT),
        ),
        gpui::KeyBinding::new("escape", CancelRename, Some(super::ENVIRONMENTS_CONTEXT)),
    ]);
}

/// The duplicate-name refusal under the rename field.
pub(crate) fn duplicate_name_message(name: &str) -> String {
    format!("Another environment is already called “{name}”.")
}

/// The row being renamed: its field and why the last submit was refused, if it was.
pub(crate) struct RenameState {
    pub(crate) id: ItemId,
    pub(crate) input: Entity<TextInput>,
    pub(crate) error: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

/// The open row menu, where it is drawn, and where the keyboard goes back to.
pub(crate) struct RowMenu {
    menu: Entity<ContextMenu>,
    position: Point<Pixels>,
    previous_focus: Option<FocusHandle>,
    _subscription: Subscription,
}

/// Why a typed name is refused, or `None` when it may be written.
pub(crate) fn refuse_name(
    name: &str,
    id: ItemId,
    environments: &[api_model::Environment],
) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some(EMPTY_NAME_MESSAGE.to_owned());
    }
    let folded = name.to_lowercase();
    environments
        .iter()
        .any(|environment| environment.id != id && environment.name.trim().to_lowercase() == folded)
        .then(|| duplicate_name_message(name))
}

impl EnvironmentsPanel {
    /// Open `id`'s action menu at `position` with the keyboard in it.
    pub(crate) fn open_row_menu(
        &mut self,
        id: ItemId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.weak_entity();
        let read_only = workspace::read_only::is_read_only(cx);
        let menu = cx.new(|cx| {
            let menu = ContextMenu::new(cx);
            if read_only {
                return menu
                    .disabled_entry(RENAME_ENTRY)
                    .hint(READ_ONLY_HINT)
                    .disabled_entry(DELETE_ENTRY)
                    .hint(READ_ONLY_HINT);
            }
            menu.entry(RENAME_ENTRY, {
                let panel = panel.clone();
                move |_event, window, cx| {
                    if panel
                        .update(cx, |panel, cx| panel.begin_rename(id, window, cx))
                        .is_err()
                    {
                        // Handled: the panel went away while its menu was open.
                    }
                }
            })
            .hint(RENAME_HINT)
            .separator()
            .danger_entry(DELETE_ENTRY, move |_event, window, cx| {
                if panel
                    .update(cx, |panel, cx| panel.begin_delete(id, window, cx))
                    .is_err()
                {
                    // Handled: the panel went away while its menu was open.
                }
            })
            .hint(DELETE_HINT)
        });
        let subscription = cx.subscribe_in(&menu, window, Self::on_row_menu_event);
        let previous_focus = window.focused(cx);
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.row_menu = Some(RowMenu {
            menu,
            position,
            previous_focus,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// The menu is done — an entry ran or Escape backed out — so it goes away and the
    /// keyboard goes back where it was when nothing else took it.
    fn on_row_menu_event(
        &mut self,
        menu: &Entity<ContextMenu>,
        event: &ContextMenuEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != ContextMenuEvent::Dismissed {
            return;
        }
        let previous = self
            .row_menu
            .take()
            .and_then(|row_menu| row_menu.previous_focus);
        if menu.read(cx).focus_handle(cx).contains_focused(window, cx) {
            let back = previous.unwrap_or_else(|| self.focus_handle.clone());
            window.focus(&back, cx);
        }
        cx.notify();
    }

    /// The open row menu as a floating overlay, or nothing.
    pub(crate) fn menu_overlay(&self, cx: &App) -> Option<AnyElement> {
        let row_menu = self.row_menu.as_ref()?;
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .child(
                    deferred(
                        anchored()
                            .anchor(Anchor::TopLeft)
                            .position(row_menu.position)
                            .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                            .child(row_menu.menu.clone()),
                    )
                    .with_priority(1),
                )
                .into_any_element(),
        )
    }

    /// Refuse a change on a read-only workspace, saying why. `true` when it may go on.
    fn writable(&self, cx: &mut Context<Self>) -> bool {
        if workspace::read_only::is_read_only(cx) {
            super::announce(
                &self.workspace,
                workspace::read_only::SAVE_REFUSED_MESSAGE,
                Severity::Error,
                cx,
            );
            return false;
        }
        true
    }

    /// `F2` or the menu's Rename: the row's name becomes a field holding it, selected so
    /// typing replaces it.
    pub(crate) fn begin_rename(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable(cx) {
            return;
        }
        let Some(name) = environment_name(id, cx) else {
            return;
        };
        let input = cx.new(|cx| TextInput::new(window, cx).without_focus_ring());
        input.update(cx, |input, cx| input.set_text(&name, cx));
        let focus_handle = input.read(cx).focus_handle(cx);
        window.focus(&focus_handle, cx);
        // Select-all rides the next frame, once the field is in the rendered tree.
        // Two frames: from the row menu, the frame after the entry still draws the menu's
        // focus path, not the field's.
        window.on_next_frame(|window, _cx| {
            window.on_next_frame(|window, cx| window.dispatch_action(Box::new(SelectAll), cx));
        });
        let submitted = cx.subscribe_in(&input, window, Self::on_rename_event);
        // A click away drops the rename without writing it, like the tree's.
        let blurred = cx.on_blur(&focus_handle, window, |panel, _window, cx| {
            if panel.renaming.take().is_some() {
                cx.notify();
            }
        });
        self.renaming = Some(RenameState {
            id,
            input,
            error: None,
            _subscriptions: [submitted, blurred],
        });
        cx.notify();
    }

    /// Escape in the rename field: drop it, and give the keyboard back to the list.
    pub(crate) fn cancel_rename(
        &mut self,
        _: &CancelRename,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    fn on_rename_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Submitted => {
                let name = input.read(cx).text();
                self.commit_rename(name, window, cx);
            }
            TextInputEvent::Changed => {
                // A refusal stands for the name it was about; typing clears it.
                if let Some(state) = self.renaming.as_mut()
                    && state.error.take().is_some()
                {
                    cx.notify();
                }
            }
        }
    }

    /// The field submitted `name`: refuse it inline, or write it.
    pub(crate) fn commit_rename(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.renaming.as_ref().map(|state| state.id) else {
            return;
        };
        let environments = cx
            .try_global::<SelectorInputs>()
            .map(|inputs| inputs.environments.clone())
            .unwrap_or_default();
        if let Some(refusal) = refuse_name(&name, id, &environments) {
            if let Some(state) = self.renaming.as_mut() {
                state.error = Some(refusal.into());
            }
            cx.notify();
            return;
        }
        let name = name.trim().to_owned();
        self.renaming = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
        let unchanged = environments
            .iter()
            .any(|environment| environment.id == id && environment.name == name);
        if unchanged || !self.writable(cx) {
            return;
        }
        let Some(root) = self.root(cx) else {
            return;
        };
        let workspace = self.workspace.clone();
        let key = self.next_key();
        let task = cx.spawn(async move |this, cx| {
            let work_root = root.clone();
            let work_name = name.clone();
            let outcome = cx
                .background_spawn(async move { rename_work(&work_root, id, &work_name) })
                .await;
            cx.update(|cx| match outcome {
                Ok(renamed) => {
                    rename_landed(&workspace, id, &name, renamed, cx);
                    super::announce(
                        &workspace,
                        format!("Renamed to {name}."),
                        Severity::Success,
                        cx,
                    );
                }
                Err(reason) => super::announce(
                    &workspace,
                    format!("Could not rename the environment to {name} — {reason}"),
                    Severity::Error,
                    cx,
                ),
            });
            this.update(cx, |panel, _cx| panel.pending_changes.remove(&key))
                .ok();
        });
        self.pending_changes.insert(key, task);
    }

    /// `Delete` or the menu's Delete: the confirm dialog. Nothing is removed until it
    /// confirms.
    pub(crate) fn begin_delete(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable(cx) {
            return;
        }
        let Some(name) = environment_name(id, cx) else {
            return;
        };
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let panel = cx.weak_entity();
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, |_window, cx| {
                DeleteEnvironmentModal::new(panel, id, name.into(), cx)
            });
        });
    }

    /// The confirm dialog's Delete: the one path that removes anything (module docs).
    pub(crate) fn confirm_delete(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if !self.writable(cx) {
            return;
        }
        let Some(root) = self.root(cx) else {
            return;
        };
        let Some(inputs) = cx.try_global::<SelectorInputs>().cloned() else {
            super::announce(
                &self.workspace,
                "Nothing was deleted — the workspace's local store is not connected.",
                Severity::Error,
                cx,
            );
            return;
        };
        let name = environment_name(id, cx).unwrap_or_default();
        let secret_store = secret_values::store(cx);
        let workspace = self.workspace.clone();
        let key = self.next_key();
        let task = cx.spawn(async move |this, cx| {
            let work_root = root.clone();
            let workspace_id = inputs.workspace_id.clone();
            let store = Arc::clone(&inputs.store);
            let outcome = cx
                .background_spawn(async move {
                    delete_work(&work_root, &workspace_id, id, &store, secret_store.as_ref())
                })
                .await;
            cx.update(|cx| {
                if outcome.file_removed {
                    delete_landed(&workspace, id, &inputs.workspace_id, cx);
                }
                let severity = if outcome.problems.is_empty() {
                    Severity::Success
                } else {
                    Severity::Error
                };
                super::announce(&workspace, outcome.message(&name), severity, cx);
            });
            this.update(cx, |panel, _cx| panel.pending_changes.remove(&key))
                .ok();
        });
        self.pending_changes.insert(key, task);
    }

    /// A key for one write's task, kept until it finishes: dropping it would cancel it.
    fn next_key(&mut self) -> u64 {
        let key = self.next_create;
        self.next_create += 1;
        key
    }
}

/// The listed environment `id`'s name.
fn environment_name(id: ItemId, cx: &App) -> Option<String> {
    cx.try_global::<SelectorInputs>()?
        .environments
        .iter()
        .find(|environment| environment.id == id)
        .map(|environment| environment.name.clone())
}

/// What a landed rename hands back to the foreground.
pub(crate) struct Renamed {
    /// The environment as written, at its new place.
    pub(crate) item: Item,
    /// The file's bytes before and after: an open variables tab follows the rename only
    /// when it had read the file as it was (`EnvEditor::follow_rename`).
    pub(crate) before: Option<Vec<u8>>,
    pub(crate) after: Option<Vec<u8>>,
    /// The workspace re-read after the write, when it could be.
    pub(crate) snapshot: Option<workspace_store::WorkspaceSnapshot>,
}

/// The rename itself, off the foreground: the environment as the disk holds it now,
/// renamed and written through [`workspace_store::save_item`].
pub(crate) fn rename_work(root: &Path, id: ItemId, name: &str) -> Result<Renamed, String> {
    let snapshot = workspace_store::open(root)
        .map_err(|error| format!("the workspace could not be read — {error}"))?;
    let Some(mut item) = snapshot.items.get(&id).cloned() else {
        return Err(String::from("it is no longer in the workspace"));
    };
    if !matches!(item.body, ItemBody::Environment(_)) {
        return Err(String::from("it is no longer an environment"));
    }
    let taken = snapshot.items.values().any(|other| {
        matches!(other.body, ItemBody::Environment(_))
            && other.id() != Some(id)
            && other.name().trim().to_lowercase() == name.trim().to_lowercase()
    });
    if taken {
        return Err(duplicate_name_message(name));
    }
    let before = item
        .path
        .as_ref()
        .and_then(|path| std::fs::read(root.join(path)).ok());
    item.set_name(name);
    let written = workspace_store::save_item(root, &item).map_err(|error| error.to_string())?;
    let after = std::fs::read(root.join(&written)).ok();
    item.path = Some(written);
    Ok(Renamed {
        item,
        before,
        after,
        snapshot: workspace_store::open(root).ok(),
    })
}

/// A rename landed: the listed environments take the new name (the active one stays
/// active — it is keyed by id), the workspace's snapshot is re-read so every open tab
/// follows, and an open variables tab on it takes the new name and file.
fn rename_landed(
    workspace: &WeakEntity<Workspace>,
    id: ItemId,
    name: &str,
    renamed: Renamed,
    cx: &mut App,
) {
    if cx.has_global::<SelectorInputs>() {
        let inputs = cx.global_mut::<SelectorInputs>();
        if let Some(environment) = inputs
            .environments
            .iter_mut()
            .find(|environment| environment.id == id)
        {
            environment.name = name.to_owned();
        }
    }
    let Renamed {
        item,
        before,
        after,
        snapshot,
    } = renamed;
    let Some(workspace) = workspace.upgrade() else {
        return;
    };
    let scope_id = id.to_string();
    for editor in env_editor::open_editors(workspace.read(cx), cx) {
        editor.update(cx, |editor, cx| {
            editor.follow_rename(&scope_id, &item, before.as_deref(), after.clone(), cx);
        });
    }
    if let Some(snapshot) = snapshot {
        apply_snapshot(&workspace, snapshot, cx);
    }
}

/// Hand a re-read snapshot to the window's [`WorkspaceOpen`].
fn apply_snapshot(
    workspace: &Entity<Workspace>,
    snapshot: workspace_store::WorkspaceSnapshot,
    cx: &mut App,
) {
    if let Some(opener) = WorkspaceOpen::for_window(workspace.entity_id(), cx) {
        opener.update(cx, |opener, cx| opener.set_snapshot(snapshot, cx));
    }
}

/// What one delete did: whether the file went, and every part that did not.
#[derive(Debug, Default)]
pub(crate) struct Deleted {
    pub(crate) file_removed: bool,
    pub(crate) local_values_removed: usize,
    pub(crate) secrets_removed: usize,
    pub(crate) problems: Vec<String>,
    pub(crate) snapshot: Option<workspace_store::WorkspaceSnapshot>,
}

impl Deleted {
    /// The one message the user sees: what was removed and what was not.
    pub(crate) fn message(&self, name: &str) -> String {
        if !self.file_removed {
            return format!(
                "Nothing was deleted — {name} could not be removed: {}",
                self.problems.join("; ")
            );
        }
        let removed = format!(
            "Deleted {name} ({} local {}, {} keychain {})",
            self.local_values_removed,
            plural(self.local_values_removed, "value", "values"),
            self.secrets_removed,
            plural(self.secrets_removed, "secret", "secrets"),
        );
        if self.problems.is_empty() {
            format!("{removed}.")
        } else {
            format!(
                "{removed}, but not everything: {}.",
                self.problems.join("; ")
            )
        }
    }
}

fn plural(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

/// The delete itself, off the foreground (module docs): the file, then this scope's local
/// values, then this scope's keychain entries.
pub(crate) fn delete_work(
    root: &Path,
    workspace_id: &str,
    id: ItemId,
    store: &Arc<Mutex<LocalStore>>,
    secret_store: Option<&Arc<dyn SecretStore>>,
) -> Deleted {
    let mut deleted = Deleted::default();
    let snapshot = match workspace_store::open(root) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            deleted
                .problems
                .push(format!("the workspace could not be read — {error}"));
            return deleted;
        }
    };
    let Some(item) = snapshot.items.get(&id).cloned() else {
        deleted
            .problems
            .push(String::from("it is no longer in the workspace"));
        return deleted;
    };
    let ItemBody::Environment(environment) = &item.body else {
        deleted
            .problems
            .push(String::from("it is no longer an environment"));
        return deleted;
    };
    if let Err(error) = remove_environment_file(root, &item) {
        deleted.problems.push(format!("its file — {error}"));
        return deleted;
    }
    deleted.file_removed = true;
    let scope_id = id.to_string();

    match remove_local_values(store, workspace_id, &scope_id) {
        Ok(count) => deleted.local_values_removed = count,
        Err(error) => deleted
            .problems
            .push(format!("its local values were not removed — {error}")),
    }

    // Every variable's entry, not only the ones marked secret now: a variable that was
    // secret once and turned plain keeps its old keychain entry until it is removed.
    let has_secrets = environment
        .variables
        .iter()
        .any(|variable| variable.kind == VariableKind::Secret);
    match secret_store {
        None if has_secrets => deleted.problems.push(format!(
            "its secret values were not removed — {}",
            secret_values::NOT_CONNECTED
        )),
        None => {}
        Some(secret_store) => {
            let mut failed = Vec::new();
            for key in environment
                .variables
                .iter()
                .map(|variable| variable.key.as_str())
            {
                match remove_secret(secret_store, workspace_id, &scope_id, key) {
                    Ok(true) => deleted.secrets_removed += 1,
                    Ok(false) => {}
                    Err(_error) => failed.push(key.to_owned()),
                }
            }
            if !failed.is_empty() {
                deleted.problems.push(format!(
                    "the keychain kept the secret values of {}",
                    failed.join(", ")
                ));
            }
        }
    }
    deleted.snapshot = workspace_store::open(root).ok();
    deleted
}

/// Remove one secret's keychain entry. `Ok(false)` when there was none.
fn remove_secret(
    store: &Arc<dyn SecretStore>,
    workspace_id: &str,
    scope_id: &str,
    variable_key: &str,
) -> Result<bool, SecretError> {
    let key = SecretKey::new(workspace_id, scope_id, variable_key)?;
    if let Err(SecretError::NotFound { .. }) = store.get(&key) {
        return Ok(false);
    }
    store.delete(&key)?;
    Ok(true)
}

/// Remove every local value stored for this workspace under `scope_id`.
fn remove_local_values(
    store: &Arc<Mutex<LocalStore>>,
    workspace_id: &str,
    scope_id: &str,
) -> Result<usize, String> {
    let store = store
        .lock()
        .map_err(|_| String::from("the local store failed earlier"))?;
    let values = store
        .local_values()
        .list(workspace_id)
        .map_err(|error| error.to_string())?;
    let mut removed = 0;
    for value in values.iter().filter(|value| value.scope_id == scope_id) {
        store
            .local_values()
            .delete(workspace_id, scope_id, &value.key)
            .map_err(|error| error.to_string())?;
        removed += 1;
    }
    Ok(removed)
}

/// Remove an environment's file. `workspace_store` writes items but does not remove
/// them, so the confinement is checked here: the file must sit directly in
/// `environments/`, and that directory must not be a symlink (an untrusted workspace
/// could point one anywhere).
fn remove_environment_file(root: &Path, item: &Item) -> std::io::Result<()> {
    let Some(relative) = item.path.as_deref() else {
        return Ok(());
    };
    let components: Vec<Component> = relative.components().collect();
    let confined = matches!(
        components.as_slice(),
        [Component::Normal(dir), Component::Normal(_)] if *dir == ENVIRONMENTS_DIR
    );
    let directory = root.join(ENVIRONMENTS_DIR);
    if !confined
        || std::fs::symlink_metadata(&directory)?
            .file_type()
            .is_symlink()
    {
        return Err(std::io::Error::other(format!(
            "{} is outside {ENVIRONMENTS_DIR}/",
            relative.display()
        )));
    }
    match std::fs::remove_file(root.join(relative)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// A delete removed the file: the list drops it, the active choice falls back to
/// "No environment" when it was this one, an open variables tab on it closes, and the
/// workspace is re-read.
fn delete_landed(workspace: &WeakEntity<Workspace>, id: ItemId, workspace_id: &str, cx: &mut App) {
    let mut was_active = false;
    if cx.has_global::<SelectorInputs>() {
        let inputs = cx.global_mut::<SelectorInputs>();
        inputs
            .environments
            .retain(|environment| environment.id != id);
        was_active = inputs.active == Some(id);
    }
    if was_active {
        select_environment(None, workspace.clone(), cx);
    }
    let Some(workspace) = workspace.upgrade() else {
        return;
    };
    let scope_id = id.to_string();
    for editor in env_editor::open_editors(workspace.read(cx), cx) {
        if editor.read(cx).is_scope(workspace_id, &scope_id) {
            let entity_id = editor.entity_id();
            let pane = workspace.read(cx).center_pane().clone();
            pane.update(cx, |pane, cx| pane.close_tab(entity_id, cx));
        }
    }
    let root: Option<PathBuf> = WorkspaceOpen::for_window(workspace.entity_id(), cx)
        .and_then(|opener| opener.read(cx).root().map(Path::to_path_buf));
    if let Some(root) = root {
        // Re-read so the app's wire drops the environment from every open tab's scopes.
        let workspace = workspace.downgrade();
        cx.spawn(async move |cx| {
            let snapshot = cx
                .background_spawn(async move { workspace_store::open(&root) })
                .await;
            cx.update(|cx| match (snapshot, workspace.upgrade()) {
                (Ok(snapshot), Some(workspace)) => apply_snapshot(&workspace, snapshot, cx),
                (Err(error), Some(workspace)) => workspace.update(cx, |workspace, cx| {
                    workspace.show_toast(
                        format!("The workspace could not be re-read after the delete — {error}"),
                        Severity::Error,
                        None,
                        cx,
                    );
                }),
                (_, None) => {}
            })
        })
        .detach();
    }
}

/// The confirm dialog behind Delete: Cancel removes nothing; Delete says what it removes.
pub(crate) struct DeleteEnvironmentModal {
    panel: WeakEntity<EnvironmentsPanel>,
    id: ItemId,
    name: SharedString,
    focus_handle: FocusHandle,
}

impl DeleteEnvironmentModal {
    fn new(
        panel: WeakEntity<EnvironmentsPanel>,
        id: ItemId,
        name: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            panel,
            id,
            name,
            focus_handle: cx.focus_handle(),
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let id = self.id;
        if self
            .panel
            .update(cx, |panel, cx| panel.confirm_delete(id, cx))
            .is_err()
        {
            // Handled: the panel went away with its window; there is nothing to delete.
        }
        cx.emit(DismissEvent);
    }
}

impl EventEmitter<DismissEvent> for DeleteEnvironmentModal {}
impl ModalView for DeleteEnvironmentModal {}

impl Focusable for DeleteEnvironmentModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DeleteEnvironmentModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = format!(
            "This removes “{}” from the workspace, with its local values and its secret \
             values in the OS keychain. It cannot be undone.",
            self.name
        );
        div().track_focus(&self.focus_handle).child(
            Modal::new(format!("Delete “{}”?", self.name))
                .content(Label::new(body).size(LabelSize::Small))
                .footer(
                    h_flex()
                        .justify_end()
                        .gap(DynamicSpacing::Base04.rems(cx))
                        .child(
                            div().debug_selector(|| DELETE_CANCEL_ID.to_owned()).child(
                                Button::new(DELETE_CANCEL_ID, "Cancel")
                                    .style(ButtonStyle::Subtle)
                                    .size(ButtonSize::Medium)
                                    .on_click(cx.listener(|_this, _event, _window, cx| {
                                        cx.emit(DismissEvent);
                                    })),
                            ),
                        )
                        .child(
                            div().debug_selector(|| DELETE_CONFIRM_ID.to_owned()).child(
                                Button::new(DELETE_CONFIRM_ID, "Delete")
                                    .style(ButtonStyle::Tinted(TintColor::Error))
                                    .size(ButtonSize::Medium)
                                    .start_icon(Icon::new(IconName::Trash))
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.confirm(cx);
                                    })),
                            ),
                        ),
                ),
        )
    }
}

#[cfg(test)]
#[path = "environments_panel_delete_keychain_tests.rs"]
mod delete_keychain_tests;
