//! The variables editor (PRD REQ-VAR-SHARE-01/02): one table over one scope's
//! variables — an environment, a collection's variables or the workspace's globals —
//! showing key, shared value, local value, kind (Default/Secret), enabled and
//! description. Saving writes the shared values to the scope's own file through
//! [`workspace_store::save_item`], the local values to `storage`'s `local_values` table
//! and the secret values to the OS keychain through [`secret_values`], all on one
//! background task; a save that fails is a toast on the workspace and leaves the editor
//! open on the rows it failed on.
//!
//! A secret row renders **no shared-value field and no local-value field**
//! (REQ-VAR-SHARE-02): a secret never has a shared value — the file records its key, kind
//! and description only, and [`workspace_store`] strips a smuggled value again on the way
//! out — and its value belongs to the OS keychain, never to the plain local store. A value
//! a hand edit or an import leaves on a secret is dropped when the rows are built: it
//! reaches neither a field nor the display. The row's one value cell is
//! [`secret_values`]'s masked field — the keychain read fills it at open and one save sets
//! what it holds back through [`secret_values`], never the file and never `storage`.
//!
//! `Decision:` the surface is a workspace tab — a [`workspace::Item`] in the
//! center pane, as Postman opens Globals, an environment or a collection's variables —
//! not a modal: one tab per scope (workspace id and scope id), which `env_editor::Open`
//! opens or activates. The tab's title is the scope's ([`EditTarget::tab_title`]), its
//! dirty dot follows every field, Ctrl+S (`workspace::Save` or `env_editor::Save`) saves
//! it, and closing a dirty tab asks Save, Discard or Cancel first
//! ([`workspace::Item::can_close`]). The layout lives in `env_editor_tab.rs`.
//!
//! `Decision:` the tab is session-only (no `persistent_id`) and is never restored
//! after a restart: its rows are read fresh from disk, the local store and the keychain
//! when it opens, and which scope it edits comes from the app's wire
//! ([`EnvEditorInputs`]), which a restore runs before. Restoring it would mean opening a
//! keychain read for a tab nobody asked for at startup, so it is skipped instead.
//!
//! `Decision:` a save that lands still closes the tab, as it closed the dialog.
//! The open-time read is what every save-ordering rule below is measured against — the
//! file fingerprint, which keychain entries this editor knows it owns, which rows were
//! loaded — and that read is only true for one save; reopening reads the scope again.
//!
//! `Decision:` [`EnvEditorInputs`] is an app-global the app's wire installs with
//! [`install_inputs`] — this crate's own [`super::selector::SelectorInputs`] shape for
//! the same "the top crate owns the inputs" problem. The wire names the scope to edit,
//! the folder its file lives in and the local store; `env_editor::Open` opens that scope
//! and an editor opened before anything is installed says so in an error toast instead
//! of silently editing nothing.
//!
//! `Decision:` the globals' shared values live in `pustman.json`, in a `variables` field
//! carried by [`api_model::Workspace::extra`]'s verbatim round-trip of unknown fields
//! (REQ-MODEL-02) and written by the same [`workspace_store::save_item`] every other item
//! uses. The workspace format (PRD §6.1) gives globals no file of their own and
//! `workspace_store` has no globals file kind, so the workspace file is the one
//! place a shared, team-visible globals list can live without inventing a file no reader
//! knows; a later change can move it and this module changes in one place.
//!
//! `Decision:` the scope id local values are keyed by is the same string
//! [`super::quick_look`] uses — the environment's or collection's [`api_model::ItemId`]
//! rendering, and [`GLOBALS_SCOPE_ID`] for the globals. It is re-stated here rather than
//! shared because that module's constant is private to it; the two must not drift apart.
//!
//! `Decision:` flipping a row to Secret destroys the text in its value fields. The text
//! cannot survive the flip: a secret has no shared value and no local value, so keeping
//! it around would only wait to be written back if the row were flipped again
//! (REQ-VAR-SHARE-02). Flipping back gives empty fields — the secret row's masked field
//! excepted, which keeps its own text (the decision below).
//!
//! `Decision:` a secret row's masked field is the truth about its keychain value at save
//! time ([`secret_values`] for the keychain side). It opens on what the open-time read
//! found (masked); a non-empty field is set under the row's key; an empty field removes
//! the entry this editor *knows* about — one its open read found, or one its own row
//! renamed away from. An entry the editor could not read is never deleted blind and
//! never copied anywhere else. A kind flip keeps the field's own text: a value the user
//! typed and has not saved survives a Secret→Default→Secret round trip, and only a field
//! never touched comes back refilled from the value read at open. One save resolves final
//! ownership per keychain key — a key it sets is never also removed, so a rotation or a
//! swap of two names cannot eat the value it just wrote — and a row that stops being
//! secret takes its known keychain entry away with its local value (the flip decision
//! above).
//!
//! `Decision:` the keychain is touched on background tasks only — the open snapshot's
//! read and one save's writes ([`secret_values`]) — and a keychain failure is a visible
//! one: the open read says what it could not read inline, a save that must write a secret
//! with no keychain connected is refused before anything is written, and every failure
//! message names exactly the parts that landed before it (never one that did not). There
//! is no fallback: a secret value is never parked in the file or in `storage` because the
//! keychain said no. Save order is the staleness re-read — a refused save writes nothing
//! anywhere — then the keychain's sets (each keeping the value it replaces), the local
//! values, a second staleness check, the file — the commit point (above) — and only after
//! the file has landed the keychain's removals. A failure before the commit point
//! restores the values the sets overwrote before it reports: what is left is at worst an
//! orphaned entry, or — when a restore itself fails — a message naming the keys that may
//! now hold the new value.
//!
//! `Decision:` the editor reads the scope as it is *now* when it opens — the item
//! through [`workspace_store`] and the local values through `storage`, both off the
//! foreground — instead of saving from the copy [`EnvEditorInputs`] was installed with:
//! a save built from that copy reverts an earlier one and writes stale rows back over a
//! teammate's `git pull`. The fingerprint a save's staleness check compares is read from
//! the *fresh* item's own file — the path the save writes to — never from the captured
//! one, and a save whose file no longer matches it is refused with an inline message
//! that writes nothing. When no current copy can be read at all — a merge-conflicted
//! file, a deleted one, an unreadable workspace — the captured rows are never what gets
//! written: the editor opens on them with an inline explanation and saving disabled, so
//! a conflict is not overwritten and a deleted file is not resurrected. An item that has
//! never been written has no file to protect and saves normally — unless its re-read
//! failed, which blocks saving like any other. After a save lands, the
//! installed inputs are refreshed to what was written — path included — so they cannot
//! go stale behind an editor that saves and closes.
//!
//! `Decision:` the **file is the commit point**: a save that cannot finish leaves the
//! shared file exactly as it found it, and every failure message names exactly the parts
//! that landed before it and the parts that were undone ("Nothing was saved; the shared
//! file is unchanged — the local values could not be saved: …", "the secret values were
//! restored to the OS keychain and some local values may have changed; the shared file is
//! unchanged — it could not be written: …"). The landing order is the staleness re-read
//! — a refused save writes nothing anywhere — then the keychain's sets, the local values,
//! the file, and then the keychain's removals (the decision below). Refusals and failures
//! show inline — the editor stays open on the rows that failed (`cookie_dialog`'s choice)
//! — and only a save that fails (or warns) after the editor is already gone becomes a
//! workspace toast.
//!
//! `Decision:` Save writes the whole scope as the editor shows it — every variable to
//! the file, each row's local value to storage, a cleared local field as a deletion
//! ("reset to shared") and every secret row's key as one too (a secret keeps no local
//! value at all), with its masked field's value going to the keychain instead — and then
//! closes the editor. The save is detached rather than stored
//! in a field (closing the editor right after Save must not cancel a write that has not
//! run — the file would keep the old values while the user believes they were saved),
//! which is only sound with the task carrying its own error report: the other half of
//! this contract is the message above.
//!
//! `Decision:` the actions are declared here (`env_editor::Open`, `env_editor::Save`)
//! rather than in `pustman_actions`: this module reaches neither that crate nor
//! `assets/keymaps/`, and the `gpui-actions-keymaps` skill's own template declares
//! actions in the feature crate. Save is dispatched by its button and by any key binding
//! over the editor's [`EDITOR_CONTEXT`]; the default binding is the app's wiring.
//!
//! Rows are added and deleted here too: typing a name into the "Add new variable"
//! placeholder row (always last in the table) appends a Default row carrying it
//! with the cursor in its key field, and each row's labelled delete button removes it. Both go through the one save
//! path above: an added row is written like any other — shared value to the file, local
//! value to storage, a secret's value to the keychain — and a deleted loaded row clears
//! its local value and removes the keychain entry the open read found for it (the
//! ownership rules above: never an entry this editor could not read, and never a key the
//! same save sets). Empty and duplicate keys are refused inline before anything is
//! written. `env_editor::Open` carries an optional `add` name (with `secret` and a
//! `ticket`): the variable line's "Set it…" for an undefined name and the Auth tab's
//! "Use variable" picker open the editor with a row for that name already added — the
//! cursor in its value field, or in its key field when no name is given — and a ticket
//! is answered with `variables::VariableCreated` once that row's save lands.
//!
//! `Decision:` `env_editor::Open` stays this crate's action and grows optional fields,
//! rather than a second `environment::AddVariable` action: "Set it…" already reaches the
//! editor through `env_editor::Open` built by name (`request_editor` cannot depend on
//! this crate), and one door with an optional row to add keeps a single open path. The
//! plain open stays spelled `Open` through a constant of the same name.
//!
//! `Decision:` a row's element id is fixed when the row is made: its position at load
//! under the scope id for a loaded row, a per-editor counter under its own `added`
//! marker for an added one — never the key (an untrusted file can carry duplicate keys
//! and `scope:key` would collide) and never recomputed, so deleting a row shifts no other
//! row's id. Lookups by key (`set_shared_value` and friends) address the loaded row that
//! opened with it; an added row is reached by its id ([`EnvEditor::row_fields`]).
//!
//! `Decision:` a read-only workspace (REQ-WSP-04, `workspace::read_only`) disables this
//! editor at both ends of a save: the fields take no typing (`set_row_read_only`, the
//! `request_editor` read-only wiring's counterpart here) and `save` refuses with
//! [`workspace::read_only::SAVE_REFUSED_MESSAGE`] **before** anything is written — no
//! local values, no keychain entries, no file — so the three stores cannot end up
//! disagreeing about a scope whose file never moves. The press is answered, not lost:
//! the message is inline where the rows are.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use api_model::{ItemId, Variable, VariableKind};
use gpui::{
    App, Context, Entity, EntityId, FocusHandle, Focusable, Global, ScrollHandle, Subscription,
    WeakEntity, Window,
};
use pustman_actions::environment::EditSecret;
use pustman_actions::variables::VariableCreated;
use secrets::{SecretError, SecretKey, SecretStore, SecretValue};
use storage::{LocalStore, LocalValue};
use text_input::TextInput;
use ui::prelude::*;
use workspace::Workspace;
use workspace_store::{Item, ItemBody, ItemProblem, ItemProblemKind};

use crate::secret_values::{self, AppliedChange, SecretChange, SecretSnapshot, SecretState};

#[cfg(test)]
#[path = "env_editor_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "env_editor_secret_flip_tests.rs"]
mod secret_flip_tests;

#[cfg(test)]
#[path = "env_editor_save_tests.rs"]
mod save_tests;

#[cfg(test)]
#[path = "env_editor_globals_tests.rs"]
mod globals_tests;

#[cfg(test)]
#[path = "env_editor_stale_read_tests.rs"]
mod stale_read_tests;

#[cfg(test)]
#[path = "env_editor_edit_secret_tests.rs"]
mod edit_secret_tests;

#[cfg(test)]
#[path = "env_editor_edit_secret_disabled_tests.rs"]
mod edit_secret_disabled_tests;

#[cfg(test)]
#[path = "env_editor_set_it_disabled_tests.rs"]
mod set_it_disabled_tests;

#[cfg(test)]
#[path = "env_editor_read_only_tests.rs"]
mod env_editor_read_only_tests;

#[cfg(test)]
#[path = "env_editor_add_delete_tests.rs"]
mod add_delete_tests;

#[cfg(test)]
#[path = "env_editor_tab_tests.rs"]
mod tab_tests;

#[cfg(test)]
#[path = "env_editor_window_close_tests.rs"]
mod window_close_tests;

#[cfg(test)]
#[path = "env_editor_tab_review_tests.rs"]
mod tab_review_tests;

#[cfg(test)]
#[path = "env_editor_design_tests.rs"]
mod design_tests;

#[cfg(test)]
#[path = "env_editor_save_race_tests.rs"]
mod save_race_tests;

#[cfg(test)]
#[path = "env_editor_open_notice_tests.rs"]
mod open_notice_tests;

#[cfg(test)]
#[path = "env_editor_test_lookup.rs"]
pub(crate) mod test_lookup;

#[path = "env_editor_write.rs"]
pub mod write;

#[path = "env_editor_tab.rs"]
mod tab;

pub use tab::{CLOSE_CONFIRM_SELECTOR, PLACEHOLDER_ROW_SELECTOR};

gpui::actions!(
    env_editor,
    [
        /// Saves the edited shared values to the file and the local values to storage.
        Save,
    ]
);

// `gpui` re-exports the `schemars` its own `Action` schema API is built on; the derive's
// generated schema impl resolves through this alias (the `environment::EditSecret` shape).
use gpui::private::schemars;

/// Opens the variables editor on the scope the app's wire installed — and, with `add`
/// set, with a new row already added for that name (module docs).
///
/// `request_editor` builds it by name (`env_editor::Open` with these fields as JSON):
/// this crate is not one it can depend on.
#[derive(
    Clone, PartialEq, Eq, Debug, Default, serde::Deserialize, schemars::JsonSchema, gpui::Action,
)]
#[action(namespace = env_editor)]
#[serde(default)]
pub struct Open {
    /// Add a variable: the new row's key, or empty for a row whose key the user types.
    /// A name the scope already has a row for aims at that row instead.
    pub add: Option<String>,
    /// The added row starts as a Secret.
    pub secret: bool,
    /// The asking field's ticket: once the added row is saved the editor answers with
    /// `variables::VariableCreated` carrying it and the saved key.
    pub ticket: Option<u64>,
}

/// The plain open — no row to add: what a key binding, the palette and every caller that
/// only wants the editor dispatch. A constant of the action type under its own name, so
/// `Open` reads as the action value exactly as it did when the action was a unit struct.
#[allow(non_upper_case_globals)]
pub const Open: Open = Open {
    add: None,
    secret: false,
    ticket: None,
};

/// The editor's key context: what a key binding names to reach its actions.
const EDITOR_CONTEXT: &str = "EnvEditor";

/// The scope id the globals' local values (and later secrets) are keyed by — the same
/// string [`super::quick_look`] uses (module docs).
const GLOBALS_SCOPE_ID: &str = "globals";

/// The globals block's label — the same string [`super::quick_look`] shows.
const GLOBALS_LABEL: &str = "Globals";

/// The field `pustman.json` carries the globals' shared values in (module docs).
const GLOBALS_VARIABLES_FIELD: &str = "variables";

/// What a cell shows where there is no value to show.
const NO_VALUE_LABEL: &str = "—";

/// The fields' placeholders — the same "an example, not a value" shape
/// `response_viewer::cookie_form` uses.
const KEY_PLACEHOLDER: &str = "e.g. base_url";
const VALUE_PLACEHOLDER: &str = "e.g. https://api.example.test";
const DESCRIPTION_PLACEHOLDER: &str = "what this variable is for";

/// How a field draws its text (design board "Environments — panel + variables
/// editor"): keys and values are content, descriptions are secondary chrome.
#[derive(Clone, Copy)]
enum FieldStyle {
    Content,
    Description,
}

/// What a row with an empty key is told before a save is refused (AGENTS.md: errors are
/// actionable).
const KEY_REQUIRED_MESSAGE: &str =
    "Every variable needs a key — fill the empty Key cell before saving.";

/// What `environment::EditSecret` is told when the scope it opened has no secret row for
/// the name the action carries: the button that dispatched it names the key
/// already, so this message names neither the key nor any value (AGENTS.md › Security).
const NO_SECRET_ROW_MESSAGE: &str = "That secret is not a variable in the scope this editor has open — set it there under its own name.";

/// The prefix and suffix around the key two rows share.
const DUPLICATE_KEY_PREFIX: &str = "Two variables share the key `";
const DUPLICATE_KEY_SUFFIX: &str = "` — keys must be unique before saving.";

/// The one message the opener shows when the app has not installed [`EnvEditorInputs`]
/// (AGENTS.md: errors reach the user, never only a log).
const NOT_WIRED_MESSAGE: &str = "The variables editor cannot save changes — the workspace folder and local store are not connected";

/// What every failed save is shown with, so the message says what did not happen before
/// it quotes the reason.
const SAVE_FAILURE_PREFIX: &str = "Could not save the variables — ";

/// What a save whose file changed on disk since the editor read it is refused with: the
/// staleness re-read runs first (module docs), so a refused save writes nothing anywhere
/// and the editor keeps its rows open on the teammate's file.
const CHANGED_ON_DISK_MESSAGE: &str = "The variables changed on disk since this editor was opened — close it and reopen it to see the current values. Nothing was saved.";

/// What a save whose file changed on disk after its first staleness check is refused
/// with, after [`landed_note`] says which parts landed and which were undone.
const CHANGED_WHILE_SAVING_MESSAGE: &str = "the shared file is unchanged — it changed on disk while saving; close this editor and reopen it to see the current values";

/// What a failure during the local values or the shared-file write is shown with, after
/// [`landed_note`] says which parts landed and which were undone (module docs).
const LOCALS_FAILED_MESSAGE: &str =
    "the shared file is unchanged — the local values could not be saved: ";
const FILE_FAILED_MESSAGE: &str = "the shared file is unchanged — it could not be written: ";

/// What the staleness check's own read failure is shown with: the re-read runs first
/// (module docs), so nothing has been written at that point.
const UNREADABLE_MESSAGE: &str =
    "Nothing was saved — the shared file could not be read to check it for changes: ";

/// The prefix every "this scope could not be re-read" message opens with (module docs),
/// before the cause.
const UNREADABLE_SCOPE_PREFIX: &str = "These variables could not be re-read from disk, so the rows show the last copy this editor was given: ";

/// What the editor opens with when the local values could not be read at open (module
/// docs): the column shows the wire's last-known values and says so.
const LOCALS_UNVERIFIED_PREFIX: &str =
    "The local values could not be read — the Local value column may be out of date: ";

/// What every "the secret values could not be read at open" message opens with (module
/// docs), before the per-key causes.
const SECRET_READ_PREFIX: &str = "The saved secret values could not be read from the OS keychain — those fields start empty and an empty field saves nothing: ";

/// What a keychain write that failed is shown with, after [`landed_note`]: no value ever
/// appears in it, only the keys a restore could not put back (module docs).
const SECRET_SET_FAILED_MESSAGE: &str = "the secret values could not be saved to the OS keychain: ";
const SECRET_SET_FAILED_REST_MESSAGE: &str = "the rest could not be saved to the OS keychain: ";

/// What [`landed_note`] says about the keychain after a failure rolled the sets back
/// (module docs): every overwritten value restored, or the keys — never the values —
/// whose restore failed.
const KEYCHAIN_RESTORED_NOTE: &str = "the secret values were restored to the OS keychain";
const KEYCHAIN_MAY_HOLD_NOTE: &str = "the OS keychain may now hold the new value for ";

/// What [`landed_note`] says about the local values: some of the clears/writes landed
/// before the failure, or the whole part landed.
const LOCALS_PARTIAL_NOTE: &str = "some local values may have changed";
const LOCALS_SAVED_NOTE: &str = "the local values were saved";

/// What a removal that could not run after the save landed is reported with: the save
/// itself is complete, but the value the user cleared, renamed away, made plain or
/// deleted is still stored (module docs). Shown as a workspace toast after the editor
/// closes.
const REMOVE_FAILED_MESSAGE: &str =
    "The variables were saved, but a secret value you removed is still stored in the OS keychain: ";

/// What a tab whose fields changed while its save ran says when the save lands: it
/// stays open on those changes instead of closing on them.
const EDITED_WHILE_SAVING_MESSAGE: &str = "The variables were saved, but changes made while saving were not — close this tab and reopen it, then make them again.";

/// What a save that must write a secret with no keychain connected is refused with,
/// before anything at all is written (module docs).
const NO_KEYCHAIN_MESSAGE: &str = "Nothing was saved — a secret value can only be kept in the OS keychain, and it is not connected";

/// What one editor session cannot know on its own: the scope to edit, the workspace
/// folder its file lives in and the local store its local values go to. See the module
/// docs for the app-global caveat this shape carries.
#[derive(Clone)]
pub struct EnvEditorInputs {
    /// The workspace the variables and their local values belong to.
    pub workspace_id: String,
    /// The workspace folder the scope's file is saved into.
    pub workspace_root: PathBuf,
    /// The scope to edit.
    pub target: EditTarget,
    /// The scope's non-secret local values (PRD REQ-VAR-SHARE-01), matched by key.
    pub local_values: Vec<LocalValue>,
    /// The app's local store the local values are saved to.
    pub store: Arc<Mutex<LocalStore>>,
}

impl Global for EnvEditorInputs {}

/// Install the inputs the opener runs with; the next `env_editor::Open` uses them.
pub fn install_inputs(cx: &mut App, inputs: EnvEditorInputs) {
    cx.set_global(inputs);
}

/// The open workspace's other editable scopes — its globals and its collections' variables
/// — beside the one [`EnvEditorInputs`] names: where `environment::EditSecret` opens when
/// the installed scope has no secret row for the name it carries ([`secret_scope`]).
///
/// `Decision:` a separate global rather than a field on [`EnvEditorInputs`]: the
/// installed scope is still what every plain open edits, and this is only the
/// fallback an `EditSecret` reads.
#[derive(Clone, Default)]
pub struct EnvEditorScopes {
    pub scopes: Vec<EnvEditorInputs>,
}

impl Global for EnvEditorScopes {}

/// Install the scopes an `environment::EditSecret` may open besides the installed one.
pub fn install_scopes(cx: &mut App, scopes: EnvEditorScopes) {
    cx.set_global(scopes);
}

/// Whether `target` holds a secret row for `name`.
fn holds_secret(target: &EditTarget, name: &str) -> bool {
    target
        .variables()
        .iter()
        .any(|variable| variable.key == name && variable.kind == VariableKind::Secret)
}

/// The scope `environment::EditSecret` for `name` opens: the installed one when it holds
/// a secret row for `name` — the active environment, whose row wins over every other
/// scope — otherwise the one other scope of the same workspace that does. A Global secret
/// set while an environment is active used to open that environment, which has no row
/// for it, so the value could not be set from "Set it…" at all.
///
/// `Decision:` when more than one other scope holds the secret (the globals and a
/// collection), which one a request resolves depends on the request, which the action
/// does not name; the installed scope is opened and its "no row" toast says so, rather
/// than guessing and letting the user set a value the send never reads.
fn secret_scope(installed: EnvEditorInputs, name: &str, cx: &App) -> EnvEditorInputs {
    if holds_secret(&installed.target, name) {
        return installed;
    }
    let Some(scopes) = cx.try_global::<EnvEditorScopes>() else {
        return installed;
    };
    let mut holding = scopes.scopes.iter().filter(|scope| {
        scope.workspace_id == installed.workspace_id && holds_secret(&scope.target, name)
    });
    match (holding.next(), holding.next()) {
        (Some(scope), None) => scope.clone(),
        _ => installed,
    }
}

/// Why an item cannot be edited as a variables scope, or cannot be written back.
/// Carries no payload on purpose: a parse or serialization error's own text can quote
/// input, and input can hold values (AGENTS.md › Security).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTargetError {
    /// The item is a folder or a request: it holds no variables.
    NotAVariableScope,
    /// The globals' `variables` field is not a variable list.
    GlobalsUnreadable,
    /// The edited variables could not be written back into the file.
    VariablesUnserializable,
}

impl fmt::Display for EditTargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAVariableScope => {
                f.write_str("only environments, collections and the globals carry variables")
            }
            Self::GlobalsUnreadable => f.write_str(
                "the `variables` field in pustman.json could not be read as a variable list",
            ),
            Self::VariablesUnserializable => {
                f.write_str("the variables could not be written back into the file")
            }
        }
    }
}

impl std::error::Error for EditTargetError {}

/// The scope one editor session edits: its variables as the file holds them, and the
/// workspace item whose file their shared values are saved to.
#[derive(Clone)]
pub struct EditTarget {
    /// The scope's name, in the dialog's title.
    label: String,
    /// The scope id the scope's local values are keyed by (module docs).
    scope_id: String,
    /// The variables as the file holds them.
    variables: Vec<Variable>,
    /// The item whose file carries the shared values: an environment's or a collection's
    /// own file, or `pustman.json` for the globals.
    item: Item,
}

impl EditTarget {
    /// A target over `item`, whose body decides the scope: an environment or a collection
    /// (their own files), or the workspace itself — the globals, whose shared values live
    /// in `pustman.json`'s `variables` field (module docs). A folder or a request holds
    /// no variables and is refused.
    pub fn new(item: Item) -> Result<Self, EditTargetError> {
        let (label, scope_id, variables) = match &item.body {
            ItemBody::Environment(environment) => (
                environment.name.clone(),
                environment.id.to_string(),
                environment.variables.clone(),
            ),
            ItemBody::Collection(collection) => (
                collection.name.clone(),
                collection.id.to_string(),
                collection.variables.clone(),
            ),
            ItemBody::Workspace(workspace) => (
                GLOBALS_LABEL.to_string(),
                GLOBALS_SCOPE_ID.to_string(),
                globals_variables(workspace)?,
            ),
            _ => return Err(EditTargetError::NotAVariableScope),
        };
        Ok(Self {
            label,
            scope_id,
            variables,
            item,
        })
    }

    /// The scope's name, in the dialog's title.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The scope's tab title: "Globals", the environment's name, or the
    /// collection's name followed by " · Variables" — a collection's own name is its
    /// requests' tab, not this one.
    pub fn tab_title(&self) -> String {
        match &self.item.body {
            ItemBody::Collection(_) => format!("{} · Variables", self.label),
            _ => self.label.clone(),
        }
    }

    /// The scope id the scope's local values are keyed by (module docs).
    pub fn scope_id(&self) -> &str {
        &self.scope_id
    }

    /// The variables as the file holds them.
    pub fn variables(&self) -> &[Variable] {
        &self.variables
    }

    /// The item's stable id: what [`workspace_store::open`] keys the current copy by.
    fn item_id(&self) -> Option<ItemId> {
        self.item.id()
    }

    /// The file the shared values live in, relative to the workspace root, once the item
    /// has been written: what the save's staleness check reads (module docs).
    pub fn file_path(&self) -> Option<&Path> {
        self.item.path.as_deref()
    }

    /// The item to hand [`workspace_store::save_item`], with `variables` in the place its
    /// body keeps them. Everything else the body holds is carried over untouched.
    fn saved_item(&self, variables: &[Variable]) -> Result<Item, EditTargetError> {
        let mut item = self.item.clone();
        match &mut item.body {
            ItemBody::Environment(environment) => environment.variables = variables.to_vec(),
            ItemBody::Collection(collection) => collection.variables = variables.to_vec(),
            ItemBody::Workspace(workspace) => {
                let value = serde_json::to_value(variables)
                    .map_err(|_| EditTargetError::VariablesUnserializable)?;
                workspace
                    .extra
                    .insert(GLOBALS_VARIABLES_FIELD.to_string(), value);
            }
            _ => return Err(EditTargetError::NotAVariableScope),
        }
        Ok(item)
    }
}

/// The globals' shared values out of `pustman.json`'s `variables` field: absent means
/// none have been written yet, present-but-unreadable is an error the caller shows.
fn globals_variables(workspace: &api_model::Workspace) -> Result<Vec<Variable>, EditTargetError> {
    match workspace.extra.get(GLOBALS_VARIABLES_FIELD) {
        None => Ok(Vec::new()),
        Some(value) => {
            serde_json::from_value(value.clone()).map_err(|_| EditTargetError::GlobalsUnreadable)
        }
    }
}

/// One variable row: its six fields, and the identity the row keeps while its key is
/// edited.
struct Row {
    /// Stable element-id base, given once when the row is made and never recomputed: the
    /// scope id plus the row's position at load, or a per-editor counter for an added row
    /// (module docs). Not the key: an untrusted file can carry duplicate keys, which
    /// `scope:key` would collide on.
    id: String,
    /// The key the row opened with: its identity for lookups, and the key a renamed
    /// row's local value is moved away from. Empty on an added row, which `added` marks.
    original_key: String,
    /// The row was added in this editor: it has nothing on disk to rename, clear
    /// or delete.
    added: bool,
    key_input: Entity<TextInput>,
    /// The shared-value field. `None` on a secret row: it renders no shared-value field
    /// (REQ-VAR-SHARE-02).
    shared_input: Option<Entity<TextInput>>,
    /// The local-value field. `None` on a secret row: a secret's value lives in the OS
    /// keychain and never in the local store.
    local_input: Option<Entity<TextInput>>,
    /// The secret row's masked value field ([`secret_values`]). `None` on a non-secret
    /// row: only a secret has a keychain value to type into.
    secret_input: Option<Entity<TextInput>>,
    /// The value the open read found — what the masked field opens on and what a flip
    /// back refills it with when the field was never touched (module docs). Held as
    /// [`SecretValue`] so nothing that formats a row can print it.
    secret_opened_value: Option<SecretValue>,
    /// The masked field's own text, kept while a kind flip has no field to hold it
    /// (module docs): what the flip back restores, so a typed value survives the round
    /// trip. Also a [`SecretValue`] — it is user-typed secret text.
    secret_draft: Option<SecretValue>,
    /// The key a keychain entry is known to live under — the key the open read found it
    /// under. What one save removes or replaces (module docs); `None` when no entry was
    /// found, so an entry this editor could not read is never deleted blind.
    secret_entry_key: Option<String>,
    kind: VariableKind,
    enabled: bool,
    description_input: Entity<TextInput>,
    /// Unknown fields the file carried, round-tripped untouched (REQ-MODEL-02).
    extra: BTreeMap<String, serde_json::Value>,
    /// The Type dropdown's button: where the keyboard returns when its menu closes.
    type_focus: FocusHandle,
    /// The delete button: a tab stop even while it is faded out at rest.
    delete_focus: FocusHandle,
}

/// A loaded row as the editor opened it: what the dirty dot compares against.
/// A secret's value is never copied here — the masked field is compared against the
/// row's own [`Row::secret_opened_value`].
struct RowBaseline {
    key: String,
    shared: Option<String>,
    local: Option<String>,
    kind: VariableKind,
    enabled: bool,
    description: String,
}

/// Which of a row's fields takes the cursor.
#[derive(Clone, Copy)]
enum RowFocus {
    Key,
    /// The row's value field: the masked keychain field on a secret, the local value
    /// otherwise — never the shared value, which is committed with the workspace: a
    /// credential the guess missed must not land there by default.
    Value,
}

/// One row as the user sees it: exactly the strings [`Render`] puts in its cells, so a
/// test can assert on the display without re-deriving it. The value columns are
/// [`Option`] on purpose — `None` is a secret row rendering no field at all (the "unset"
/// of REQ-VAR-SHARE-02), not an empty cell. [`DisplayedRow::secret`] is the mirror image:
/// `Some` on a secret row only, and always the masked stand-ins — it can never carry the
/// value (module docs).
pub struct DisplayedRow {
    pub key: String,
    pub shared: Option<String>,
    pub local: Option<String>,
    /// The secret row's masked field as its cell paints it: one stand-in per character of
    /// the value, never the value itself (`TextInput::display_text`).
    pub secret: Option<String>,
    /// The kind word: "Default" or "Secret".
    pub kind: String,
    pub enabled: bool,
    pub description: String,
}

/// A loaded row deleted in this editor: what one save still owes the stores.
struct DeletedRow {
    /// The key it opened with: its local value is cleared.
    original_key: String,
    /// The keychain entry the open read found for it — the only one a delete removes
    /// (module docs: never an entry this editor could not read).
    secret_entry_key: Option<String>,
}

/// One row's fields, by row id — how a test (and the opener) reaches an added row,
/// which has no key it opened with. Value fields are `None` where the kind keeps none.
pub struct RowFields {
    pub key: Entity<TextInput>,
    pub shared: Option<Entity<TextInput>>,
    pub local: Option<Entity<TextInput>>,
    pub secret: Option<Entity<TextInput>>,
    pub description: Entity<TextInput>,
}

/// What one save writes: the file's new variables and the local store's new rows.
struct Collected {
    /// The variables to write to the file, in row order.
    variables: Vec<Variable>,
    /// The local values to write, one per row that has one.
    local_writes: Vec<LocalValue>,
    /// Keys whose local value goes away: a cleared local field — "reset to shared"
    /// (REQ-VAR-SHARE-01) — a secret row's key (a secret keeps no local value at all),
    /// or the old key of a renamed row.
    local_clears: Vec<String>,
    /// The keychain sets one save performs ([`secret_values`]), in row order: each
    /// secret's field value under its key. Applied before anything else (module docs).
    secret_sets: Vec<SecretChange>,
    /// The keychain removals one save performs, in row order — every key this save sets
    /// is filtered out of here first (module docs), and what is left runs only after the
    /// shared file has landed.
    secret_removes: Vec<SecretChange>,
}

/// What [`read_scope`] hands the editor when it opens (module docs): the scope as it is
/// on disk and in the local store right now, plus the file fingerprint a save
/// re-checks.
pub struct OpenedScope {
    target: EditTarget,
    local_values: Vec<LocalValue>,
    /// The scope's file as it was read — [`None`] when the item has never been written,
    /// so it has no file to go stale.
    fingerprint: Option<Vec<u8>>,
    /// What the editor opens saying, when the scope could not be verified.
    notice: Option<SharedString>,
    /// No current copy of the scope could be read (module docs): the rows are the
    /// wire's last copy and nothing may be saved over the file they describe.
    save_blocked: bool,
    /// The secret rows' keychain state as the open-time read found it (module docs).
    secrets: Vec<SecretSnapshot>,
}

/// What one save writes and re-checks first, gathered on the foreground before the task
/// starts (module docs).
struct SavePlan {
    root: PathBuf,
    /// The file the shared values live in, when the scope has one.
    file_path: Option<PathBuf>,
    /// The file as the editor read it: what the staleness check compares against.
    fingerprint: Option<Vec<u8>>,
    item: Item,
    collected: Collected,
    workspace_id: String,
    scope_id: String,
    /// The keychain the secret changes go to. [`None`] means none connected, which a save
    /// that has secret changes refuses before it writes (module docs).
    secret_store: Option<Arc<dyn SecretStore>>,
}

/// What one save wrote: the file it landed, and a warning that must still reach the
/// user — a keychain entry the removals could not clean up. The save itself landed
/// (module docs), so this is reported after the editor closes, as a workspace toast.
struct Written {
    file: PathBuf,
    warning: Option<String>,
}

/// Why a save did not write everything: the full message the user is shown, said against
/// what actually landed before it (module docs — [`landed_note`]).
struct SaveFailure(String);

impl SaveFailure {
    /// What the user is shown, inline where the rows are (module docs).
    fn message(self) -> String {
        self.0
    }
}

/// The variables editor: one scope's rows, their editable values and the save that lands
/// them.
pub struct EnvEditor {
    focus_handle: FocusHandle,
    /// Where a save that fails after the editor closed reports itself.
    workspace: WeakEntity<Workspace>,
    workspace_id: String,
    workspace_root: PathBuf,
    target: EditTarget,
    rows: Vec<Row>,
    store: Arc<Mutex<LocalStore>>,
    /// The scope's file as it was read: what a save re-checks before it writes (module
    /// docs).
    fingerprint: Option<Vec<u8>>,
    /// No current copy of the scope could be read (module docs): the rows shown are the
    /// wire's last copy and saving is refused.
    save_blocked: bool,
    /// The keychain the secret rows' values live in ([`secret_values`]), when one is
    /// connected.
    secret_store: Option<Arc<dyn SecretStore>>,
    /// A save is in flight: the button says so, a second save waits for it, and every
    /// field takes no typing until it lands — a save closes the tab, so an
    /// edit typed meanwhile would be lost.
    saving: bool,
    /// How many edits the fields have taken: what a landed save compares with the count
    /// it started at, so a tab that changed while saving stays open instead of closing
    /// on edits the save never wrote.
    edits: u64,
    /// The loaded rows deleted in this editor: what one save clears from the local
    /// store and, for a secret the open read found, removes from the keychain.
    deleted: Vec<DeletedRow>,
    /// The next added row's number: added rows' ids never collide or shift (module docs).
    next_added_row: u64,
    /// The added row a "Use variable" field is waiting on, and its ticket: once a
    /// save lands, `variables::VariableCreated` answers with the row's saved key.
    pending_ticket: Option<(String, u64)>,
    /// The table's scroll position: an added row is scrolled into view.
    scroll_handle: ScrollHandle,
    /// Why the last save did not happen (or why the local values may be out of date),
    /// shown in the tab — inline, where the rows are (the `cookie_dialog` shape).
    error: Option<SharedString>,
    /// The loaded rows as they opened, by row id: what the dirty dot compares against.
    baseline: BTreeMap<String, RowBaseline>,
    /// The tab's dirty dot: some row differs from the baseline, or one was deleted.
    dirty: bool,
    /// The header's "Filter variables" field: it matches names, never values.
    filter_input: Entity<TextInput>,
    /// The rows the filter hides, by row id — worked out on each change, never in render.
    filtered_out: BTreeSet<String>,
    /// The "Add new variable" placeholder row's key field.
    placeholder_input: Entity<TextInput>,
    /// That field's focus handle: the add control's, where focus goes when the last row
    /// is deleted.
    add_focus: FocusHandle,
    /// The close confirmation is showing: a close was asked for with unsaved
    /// changes.
    confirming_close: bool,
    /// The window is closing and waits on this tab's answer (Save, Discard or Cancel):
    /// `true` once the tab saved or discarded, `false` on Cancel or a failed save
    /// (`workspace::Item::ask_before_window_close`).
    window_close_answer: Option<workspace::WindowCloseAnswer>,
    /// The close confirmation's Save button: where the keyboard goes when it asks.
    close_save_focus: FocusHandle,
    /// The open Type dropdown: the row it belongs to, the menu and its subscription.
    type_menu: Option<(String, Entity<ContextMenu>, Subscription)>,
    /// Where the keyboard was when the tab opened: it goes back there when the tab
    /// closes, the way the dialog handed focus back.
    return_focus: Option<FocusHandle>,
    /// The tab that was in front when this one opened: it comes back to the front when
    /// this tab closes — the request tab the "Set it…" came from, not a neighbour.
    return_tab: Option<EntityId>,
    _subscriptions: Vec<Subscription>,
}

impl EnvEditor {
    /// An editor over the scope `opened` read (module docs): its rows are what the file
    /// and the local store hold right now. Nothing here touches disk.
    pub fn new(
        inputs: EnvEditorInputs,
        opened: OpenedScope,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let EnvEditorInputs {
            workspace_id,
            workspace_root,
            store,
            ..
        } = inputs;
        let OpenedScope {
            target,
            local_values,
            fingerprint,
            notice,
            save_blocked,
            secrets,
        } = opened;
        let scope_id = target.scope_id().to_owned();
        // Annotated: with the type left to the struct field below, `for row in &rows`
        // overflows trait resolution on macOS (E0275 through itertools' IntoIterator impls).
        let rows: Vec<Row> = target
            .variables()
            .iter()
            .enumerate()
            .map(|(index, variable)| {
                build_row(
                    variable,
                    index,
                    &scope_id,
                    &local_values,
                    &secrets,
                    window,
                    cx,
                )
            })
            .collect();
        let (filter_input, placeholder_input, subscriptions) = Self::build_chrome(window, cx);
        // A read-only workspace takes no typing anywhere in the tab (REQ-WSP-04).
        if workspace::read_only::is_read_only(cx) {
            for row in &rows {
                set_row_read_only(row, true, cx);
            }
            placeholder_input.update(cx, |field, cx| field.set_read_only(true, cx));
        }
        let baseline = rows
            .iter()
            .map(|row| {
                let text = |field: &Option<Entity<TextInput>>| {
                    field.as_ref().map(|field| field.read(cx).text())
                };
                (
                    row.id.clone(),
                    RowBaseline {
                        key: row.key_input.read(cx).text(),
                        shared: text(&row.shared_input),
                        local: text(&row.local_input),
                        kind: row.kind,
                        enabled: row.enabled,
                        description: row.description_input.read(cx).text(),
                    },
                )
            })
            .collect();
        for row in &rows {
            watch_row(row, cx);
        }
        Self {
            focus_handle: cx.focus_handle(),
            workspace,
            workspace_id,
            workspace_root,
            target,
            rows,
            store,
            secret_store: secret_values::store(cx),
            fingerprint,
            save_blocked,
            saving: false,
            edits: 0,
            deleted: Vec::new(),
            next_added_row: 0,
            pending_ticket: None,
            scroll_handle: ScrollHandle::new(),
            error: notice,
            baseline,
            dirty: false,
            filter_input,
            filtered_out: BTreeSet::new(),
            add_focus: placeholder_input.read(cx).focus_handle(cx),
            placeholder_input,
            confirming_close: false,
            window_close_answer: None,
            close_save_focus: cx.focus_handle().tab_stop(true),
            type_menu: None,
            return_focus: None,
            return_tab: None,
            _subscriptions: subscriptions,
        }
    }

    /// Why the last save did not happen, while the dialog says so.
    pub fn error(&self) -> Option<SharedString> {
        self.error.clone()
    }

    /// Every row as the user sees it, in display order.
    pub fn displayed_rows(&self, cx: &App) -> Vec<DisplayedRow> {
        self.rows
            .iter()
            .map(|row| DisplayedRow {
                key: row.key_input.read(cx).text(),
                shared: row.shared_input.as_ref().map(|field| field.read(cx).text()),
                local: row.local_input.as_ref().map(|field| field.read(cx).text()),
                secret: row
                    .secret_input
                    .as_ref()
                    .map(|field| field.read(cx).display_text()),
                kind: kind_word(row.kind).to_string(),
                enabled: row.enabled,
                description: row.description_input.read(cx).text(),
            })
            .collect()
    }

    /// The shared-value field of the row that opened with `key` — [`None`] on a secret
    /// row, which renders no shared-value field (REQ-VAR-SHARE-02).
    pub fn shared_value_field(&self, key: &str) -> Option<Entity<TextInput>> {
        self.row_by_key(key)?.shared_input.clone()
    }

    /// The local-value field of the row that opened with `key` — [`None`] on a secret
    /// row, whose value lives in the OS keychain.
    pub fn local_value_field(&self, key: &str) -> Option<Entity<TextInput>> {
        self.row_by_key(key)?.local_input.clone()
    }

    /// The masked value field of the row that opened with `key` ([`secret_values`]) —
    /// [`Some`] on a secret row only.
    pub fn secret_value_field(&self, key: &str) -> Option<Entity<TextInput>> {
        self.row_by_key(key)?.secret_input.clone()
    }

    /// Fill the masked value field of `key`'s row as keystrokes would. `false` when the
    /// row has no such field.
    pub fn set_secret_value(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(field) = self
            .row_by_key(key)
            .and_then(|row| row.secret_input.clone())
        else {
            return false;
        };
        field.update(cx, |field, cx| field.set_text(text, cx));
        true
    }

    /// Fill the shared-value field of `key`'s row as keystrokes would. `false` when the
    /// row has no such field.
    pub fn set_shared_value(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(field) = self
            .row_by_key(key)
            .and_then(|row| row.shared_input.clone())
        else {
            return false;
        };
        field.update(cx, |field, cx| field.set_text(text, cx));
        true
    }

    /// Fill the key field of `key`'s row as keystrokes would — a rename. `false` when
    /// there is no such row.
    pub fn set_key(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.row_by_key(key).map(|row| row.key_input.clone()) else {
            return false;
        };
        field.update(cx, |field, cx| field.set_text(text, cx));
        true
    }

    /// Fill the local-value field of `key`'s row as keystrokes would. `false` when the
    /// row has no such field.
    pub fn set_local_value(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.row_by_key(key).and_then(|row| row.local_input.clone()) else {
            return false;
        };
        field.update(cx, |field, cx| field.set_text(text, cx));
        true
    }

    /// Flip one row's kind as its Secret checkbox does: a secret row keeps neither value
    /// field (module docs), and the text they held is destroyed with them. `false` when
    /// there is no such row.
    pub fn set_secret(
        &mut self,
        key: &str,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(row) = self.row_by_key(key) else {
            return false;
        };
        let row_id = row.id.clone();
        self.set_kind(&row_id, secret, window, cx);
        true
    }

    /// Turn one row's Secret checkbox: a secret row keeps neither value field (module
    /// docs), and the text they held is destroyed with them.
    fn set_kind(
        &mut self,
        row_id: &str,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = if secret {
            VariableKind::Secret
        } else {
            VariableKind::Default
        };
        if self.saving {
            return;
        }
        let Some(row) = self.row_mut_by_id(row_id) else {
            return;
        };
        if row.kind == kind {
            return;
        }
        row.kind = kind;
        row.shared_input = (!secret).then(|| make_field(VALUE_PLACEHOLDER, "", window, cx));
        row.local_input = (!secret).then(|| make_field(VALUE_PLACEHOLDER, "", window, cx));
        if secret {
            // Flipping back keeps the field's own text (module docs): a typed, unsaved
            // value survives the round trip. Only a field never touched comes back
            // refilled from the value read at open.
            let restore = row
                .secret_draft
                .as_ref()
                .or(row.secret_opened_value.as_ref())
                .map(|value| value.expose().to_string())
                .unwrap_or_default();
            row.secret_input = Some(secret_values::make_secret_field(&restore, window, cx));
        } else {
            // Flipping away keeps the field's text in the row — the draft the flip back
            // restores (module docs) — instead of destroying it with the field.
            let draft = row
                .secret_input
                .as_ref()
                .map(|field| SecretValue::new(field.read(cx).text()));
            row.secret_input = None;
            row.secret_draft = draft;
        }
        // The fields a flip just built follow the workspace too (REQ-WSP-04).
        if workspace::read_only::is_read_only(cx) {
            set_row_read_only(row, true, cx);
        }
        if let Some(row) = self.rows.iter().find(|row| row.id == row_id) {
            watch_row(row, cx);
        }
        self.refresh_derived(cx);
        cx.notify();
    }

    /// Every row's stable id, in display order.
    pub fn row_ids(&self) -> Vec<String> {
        self.rows.iter().map(|row| row.id.clone()).collect()
    }

    /// The fields of the row with this id — how an added row, which opened with no key,
    /// is reached.
    pub fn row_fields(&self, row_id: &str) -> Option<RowFields> {
        let row = self.rows.iter().find(|row| row.id == row_id)?;
        Some(RowFields {
            key: row.key_input.clone(),
            shared: row.shared_input.clone(),
            local: row.local_input.clone(),
            secret: row.secret_input.clone(),
            description: row.description_input.clone(),
        })
    }

    /// Flip the kind of the row with this id, as its Secret checkbox does.
    pub fn set_row_secret(
        &mut self,
        row_id: &str,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_kind(row_id, secret, window, cx);
    }

    /// Add a variable: append an empty Default row and put the cursor in its key
    /// field — what `env_editor::Open { add: Some("") }` does. Returns the new row's id; `None` in a read-only workspace, which takes no
    /// edits (REQ-WSP-04).
    pub fn add_variable(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        let row_id = self.add_row("", false, window, cx)?;
        self.focus_row(&row_id, RowFocus::Key, window, cx);
        Some(row_id)
    }

    /// Append an added row keyed `name` (possibly empty), Secret when `secret` — the one
    /// path the button and the "Set it…"/"Use variable" opens share. `None` in a
    /// read-only workspace.
    fn add_row(
        &mut self,
        name: &str,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if workspace::read_only::is_read_only(cx) {
            self.show_error(
                SharedString::new_static(workspace::read_only::SAVE_REFUSED_MESSAGE),
                cx,
            );
            return None;
        }
        if self.saving {
            return None;
        }
        // A per-editor counter under its own marker: never a load position, so an added
        // row's id cannot collide with a loaded row's or shift when a row is deleted.
        let id = format!("{}:added:{}", self.target.scope_id(), self.next_added_row);
        self.next_added_row += 1;
        let row = Row {
            id: id.clone(),
            original_key: String::new(),
            added: true,
            key_input: make_field(KEY_PLACEHOLDER, name, window, cx),
            shared_input: (!secret).then(|| make_field(VALUE_PLACEHOLDER, "", window, cx)),
            local_input: (!secret).then(|| make_field(VALUE_PLACEHOLDER, "", window, cx)),
            secret_input: secret.then(|| secret_values::make_secret_field("", window, cx)),
            secret_opened_value: None,
            secret_draft: None,
            secret_entry_key: None,
            kind: if secret {
                VariableKind::Secret
            } else {
                VariableKind::Default
            },
            enabled: true,
            description_input: make_field(DESCRIPTION_PLACEHOLDER, "", window, cx),
            extra: BTreeMap::new(),
            type_focus: cx.focus_handle().tab_stop(true),
            delete_focus: cx.focus_handle().tab_stop(true),
        };
        watch_row(&row, cx);
        self.rows.push(row);
        // Added rows go last: bring the bottom of the table into view.
        self.scroll_handle.scroll_to_bottom();
        self.refresh_derived(cx);
        cx.notify();
        Some(id)
    }

    /// Delete the row with this id. A loaded row is remembered so the save clears
    /// its local value and removes the keychain entry the open read found for it (module
    /// docs); an added row simply goes. A read-only workspace takes no edits. The cursor
    /// moves to the next row's key field, else the previous row's, else the "Add new
    /// variable" placeholder row, so the keyboard is never left on a control that is gone.
    pub fn delete_row(&mut self, row_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if workspace::read_only::is_read_only(cx) {
            self.show_error(
                SharedString::new_static(workspace::read_only::SAVE_REFUSED_MESSAGE),
                cx,
            );
            return;
        }
        let Some(position) = self.rows.iter().position(|row| row.id == row_id) else {
            return;
        };
        let row = self.rows.remove(position);
        if !row.added {
            self.deleted.push(DeletedRow {
                original_key: row.original_key,
                secret_entry_key: row.secret_entry_key,
            });
        }
        if self
            .pending_ticket
            .as_ref()
            .is_some_and(|(pending, _)| pending == row_id)
        {
            self.pending_ticket = None;
        }
        let neighbour = self
            .rows
            .get(position)
            .or_else(|| {
                position
                    .checked_sub(1)
                    .and_then(|index| self.rows.get(index))
            })
            .map(|row| row.id.clone());
        match neighbour {
            Some(neighbour) => self.focus_row(&neighbour, RowFocus::Key, window, cx),
            None => {
                window.focus(&self.add_focus, cx);
            }
        }
        self.refresh_derived(cx);
        cx.notify();
    }

    /// Put the cursor in one of a row's fields.
    fn focus_row(&self, row_id: &str, focus: RowFocus, window: &mut Window, cx: &mut App) {
        let Some(row) = self.rows.iter().find(|row| row.id == row_id) else {
            return;
        };
        let field = match focus {
            RowFocus::Key => Some(&row.key_input),
            RowFocus::Value => row
                .secret_input
                .as_ref()
                .or(row.local_input.as_ref())
                .or(Some(&row.key_input)),
        };
        if let Some(field) = field {
            let handle = field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    /// The `env_editor::Open { add, .. }` door: a new row keyed `name`, or the row
    /// already carrying that key, with the cursor in its value field — in its key field
    /// when there is no name yet. A `ticket` is answered once the row's save lands.
    fn add_or_aim(
        &mut self,
        name: &str,
        secret: bool,
        ticket: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = name.trim();
        let existing = (!name.is_empty())
            .then(|| {
                self.rows
                    .iter()
                    .find(|row| row.key_input.read(cx).text().trim() == name)
                    .map(|row| row.id.clone())
            })
            .flatten();
        let row_id = match existing {
            Some(row_id) => row_id,
            None => match self.add_row(name, secret, window, cx) {
                Some(row_id) => row_id,
                None => return,
            },
        };
        if let Some(ticket) = ticket {
            self.pending_ticket = Some((row_id.clone(), ticket));
        }
        let focus = if name.is_empty() {
            RowFocus::Key
        } else {
            RowFocus::Value
        };
        self.focus_row(&row_id, focus, window, cx);
    }

    /// Turn one row's Enabled checkbox.
    fn set_enabled(&mut self, row_id: &str, enabled: bool, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(row) = self.row_mut_by_id(row_id) else {
            return;
        };
        row.enabled = enabled;
        self.refresh_derived(cx);
        cx.notify();
    }

    /// Save the scope as the editor shows it (module docs): the staleness re-read — a
    /// refused save writes nothing anywhere — then the keychain's sets, the local values,
    /// the shared file (the commit point) and the keychain's removals, all off the
    /// foreground thread, then close the tab.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A read-only workspace refuses before anything is written anywhere (REQ-WSP-04):
        // no local values, no keychain entries, no file (module docs). The press is
        // answered with the message every other read-only save press gets.
        if workspace::read_only::is_read_only(cx) {
            self.show_error(
                SharedString::new_static(workspace::read_only::SAVE_REFUSED_MESSAGE),
                cx,
            );
            return;
        }
        // A scope with no current copy on disk is never saved from the wire's last one
        // (module docs): the banner already says why.
        if self.saving || self.save_blocked {
            return;
        }
        let collected = match self.collect(cx) {
            Ok(collected) => collected,
            Err(message) => {
                self.show_error(message, cx);
                return;
            }
        };
        let item = match self.target.saved_item(&collected.variables) {
            Ok(item) => item,
            Err(error) => {
                self.show_error(format!("{SAVE_FAILURE_PREFIX}{error}"), cx);
                return;
            }
        };
        // A secret value has exactly one home (module docs): with no keychain connected
        // the save is refused before anything is written — never dropped, never written
        // somewhere else.
        if (!collected.secret_sets.is_empty() || !collected.secret_removes.is_empty())
            && self.secret_store.is_none()
        {
            self.show_error(SharedString::new_static(NO_KEYCHAIN_MESSAGE), cx);
            return;
        }
        self.error = None;
        self.set_saving(true, cx);
        let edits_at_save = self.edits;
        let plan = SavePlan {
            root: self.workspace_root.clone(),
            file_path: self.target.file_path().map(Path::to_path_buf),
            fingerprint: self.fingerprint.clone(),
            item,
            collected,
            workspace_id: self.workspace_id.clone(),
            scope_id: self.target.scope_id().to_owned(),
            secret_store: self.secret_store.clone(),
        };
        // The answer a waiting "Use variable" field gets once this lands: its
        // ticket and the key the added row is saved under — never a value.
        let created = self.pending_ticket.as_ref().and_then(|(row_id, ticket)| {
            self.rows
                .iter()
                .find(|row| &row.id == row_id)
                .map(|row| VariableCreated {
                    ticket: *ticket,
                    name: row.key_input.read(cx).text().trim().to_owned(),
                })
        });
        // What the installed inputs are refreshed to once this lands (module docs).
        let saved_item = plan.item.clone();
        let saved_locals = plan.collected.local_writes.clone();
        let store = Arc::clone(&self.store);
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { persist_scope(plan, store) })
                .await;
            match outcome {
                Ok(written) => {
                    if this
                        .update_in(cx, |this, window, cx| {
                            this.refresh_installed_inputs(
                                &saved_item,
                                &written.file,
                                &saved_locals,
                                cx,
                            );
                            this.set_saving(false, cx);
                            if this.edits == edits_at_save {
                                this.close_own_tab(window, cx);
                                this.answer_window_close(true, cx);
                            } else {
                                // Edits landed while the save ran (the fields refuse
                                // typing, so only a path that sets text can get here):
                                // the tab stays open and dirty rather than dropping them.
                                this.show_error(EDITED_WHILE_SAVING_MESSAGE, cx);
                            }
                        })
                        .is_err()
                    {
                        // Handled: the editor closed before the save landed. The write
                        // still happened and there is nothing left to close.
                    }
                    // Answered after the scopes were refreshed above, so the field that
                    // binds itself to the new name resolves it at once.
                    if let Some(created) = created
                        && cx
                            .update(|window, cx| window.dispatch_action(Box::new(created), cx))
                            .is_err()
                    {
                        // Handled: the window closed while the save landed; the field
                        // that asked went with it.
                    }
                    // The save landed, so its one warning — a removal that could not
                    // run (module docs) — is reported where a dismissed editor's
                    // messages go.
                    if let Some(warning) = written.warning
                        && workspace
                            .update(cx, |workspace, cx| {
                                workspace.show_toast(warning, Severity::Warning, None, cx);
                            })
                            .is_err()
                    {
                        // Handled: the workspace went away with its window; the saved
                        // variables are on disk either way.
                    }
                }
                Err(failure) => {
                    let message = failure.message();
                    let delivered = this.update(cx, |this, cx| {
                        this.set_saving(false, cx);
                        this.show_error(message.clone(), cx);
                    });
                    if delivered.is_err()
                        && workspace
                            .update(cx, |workspace, cx| {
                                workspace.show_toast(message, Severity::Error, None, cx);
                            })
                            .is_err()
                    {
                        // Handled: the editor and the workspace both went away with
                        // the window; there is no one left to tell that the save failed.
                    }
                }
            }
        })
        .detach();
    }

    /// Point the installed [`EnvEditorInputs`] at what was just saved (module docs), so
    /// the wire's copy cannot go stale behind an editor that saves and closes.
    fn refresh_installed_inputs(
        &self,
        saved_item: &Item,
        written: &Path,
        saved_locals: &[LocalValue],
        cx: &mut Context<Self>,
    ) {
        refresh_installed_inputs(
            &self.workspace_id,
            self.target.scope_id(),
            saved_item,
            written,
            saved_locals,
            cx,
        );
    }
}

/// Point the installed [`EnvEditorInputs`] at what a save of `scope_id` just wrote, when
/// they are that scope's — the editor's save and [`write::write_variable`] both land
/// here, so the wire's copy follows either.
fn refresh_installed_inputs(
    workspace_id: &str,
    scope_id: &str,
    saved_item: &Item,
    written: &Path,
    saved_locals: &[LocalValue],
    cx: &mut App,
) {
    if !cx.has_global::<EnvEditorInputs>() {
        return;
    }
    let inputs = cx.global_mut::<EnvEditorInputs>();
    if inputs.workspace_id != workspace_id || inputs.target.scope_id() != scope_id {
        return;
    }
    let mut saved_item = saved_item.clone();
    // The file `save_item` wrote is where the item lives now: a never-written item's
    // first save gives it a path for the first time, and an item without one is
    // re-suffixed instead of written over its own file next time.
    saved_item.path = Some(written.to_path_buf());
    // The body just came out of `saved_item`, which built it, so this re-read of the
    // variables cannot fail where that build did not.
    if let Ok(target) = EditTarget::new(saved_item) {
        inputs.target = target;
    }
    inputs.local_values = saved_locals.to_vec();
}

impl EnvEditor {
    /// The rows as one save writes them, or why there is not one: every key is filled and
    /// unique, a secret carries no value, and a cleared local field is a deletion.
    fn collect(&self, cx: &App) -> Result<Collected, SharedString> {
        let mut variables = Vec::with_capacity(self.rows.len());
        let mut local_writes = Vec::new();
        let mut local_clears = Vec::new();
        let mut secret_sets = Vec::new();
        let mut secret_removes = Vec::new();
        let mut seen = BTreeSet::new();
        for row in &self.rows {
            let key = row.key_input.read(cx).text().trim().to_owned();
            if key.is_empty() {
                return Err(SharedString::new_static(KEY_REQUIRED_MESSAGE));
            }
            if !seen.insert(key.clone()) {
                return Err(SharedString::from(format!(
                    "{DUPLICATE_KEY_PREFIX}{key}{DUPLICATE_KEY_SUFFIX}"
                )));
            }
            let secret = row.kind == VariableKind::Secret;
            let description = row.description_input.read(cx).text().trim().to_owned();
            variables.push(Variable {
                key: key.clone(),
                // A secret has no shared value, whatever its field once held
                // (REQ-VAR-SHARE-02), and an emptied field is "no value", not "".
                value: if secret {
                    None
                } else {
                    row.shared_input
                        .as_ref()
                        .map(|field| field.read(cx).text())
                        .filter(|text| !text.is_empty())
                },
                kind: row.kind,
                enabled: row.enabled,
                description: (!description.is_empty()).then_some(description),
                extra: row.extra.clone(),
            });
            if !row.added && row.original_key != key {
                local_clears.push(row.original_key.clone());
            }
            if secret {
                // A secret keeps no local value at all (its value is the OS keychain's):
                // whatever a previous session or this row's own kind flip left under
                // this key goes, or the plaintext outlives the flip (REQ-VAR-SHARE-02).
                local_clears.push(key.clone());
                // The keychain side (module docs): the masked field's text is the truth.
                let text = row
                    .secret_input
                    .as_ref()
                    .map(|field| field.read(cx).text())
                    .unwrap_or_default();
                if text.is_empty() {
                    // An empty field removes the entry this editor knows about (module
                    // docs) and nothing else.
                    if let Some(entry_key) = &row.secret_entry_key {
                        secret_removes.push(
                            SecretChange::remove(
                                &self.workspace_id,
                                self.target.scope_id(),
                                entry_key,
                            )
                            .map_err(secret_write_failure)?,
                        );
                    }
                } else {
                    secret_sets.push(
                        SecretChange::set(
                            &self.workspace_id,
                            self.target.scope_id(),
                            &key,
                            // Kept exact and untrimmed, like any password
                            // (`secret_values`'s contract).
                            &text,
                        )
                        .map_err(secret_write_failure)?,
                    );
                    if let Some(entry_key) = &row.secret_entry_key
                        && entry_key != &key
                    {
                        secret_removes.push(
                            SecretChange::remove(
                                &self.workspace_id,
                                self.target.scope_id(),
                                entry_key,
                            )
                            .map_err(secret_write_failure)?,
                        );
                    }
                }
                continue;
            }
            match row.local_input.as_ref().map(|field| field.read(cx).text()) {
                Some(text) if !text.is_empty() => local_writes.push(LocalValue {
                    workspace_id: self.workspace_id.clone(),
                    scope_id: self.target.scope_id().to_owned(),
                    key: key.clone(),
                    value: text,
                }),
                _ => local_clears.push(key),
            }
            // A row that is no longer a secret takes its known keychain entry away with
            // it (module docs): the value must not outlive the kind flip.
            if let Some(entry_key) = &row.secret_entry_key {
                secret_removes.push(
                    SecretChange::remove(&self.workspace_id, self.target.scope_id(), entry_key)
                        .map_err(secret_write_failure)?,
                );
            }
        }
        // A deleted row takes its local value and the keychain entry this editor
        // knows about with it — the same ownership rules as a kind flip (module docs).
        for deleted in &self.deleted {
            local_clears.push(deleted.original_key.clone());
            if let Some(entry_key) = &deleted.secret_entry_key {
                secret_removes.push(
                    SecretChange::remove(&self.workspace_id, self.target.scope_id(), entry_key)
                        .map_err(secret_write_failure)?,
                );
            }
        }
        // Final keychain ownership (module docs): a key this save sets is never also
        // removed — a rotation's or a swap's old name can name a key another row is
        // setting right now, and the removal would eat the value just written.
        let set_keys: BTreeSet<String> = secret_sets
            .iter()
            .map(|change| change.key().account())
            .collect();
        secret_removes.retain(|change| !set_keys.contains(&change.key().account()));
        Ok(Collected {
            variables,
            local_writes,
            local_clears,
            secret_sets,
            secret_removes,
        })
    }

    /// Show `message` in the dialog — inline, where the rows it failed on are
    /// (AGENTS.md: errors reach the user).
    fn show_error(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        // A window close waiting on this tab stops: the changes are still unsaved and
        // the message says why.
        self.answer_window_close(false, cx);
        cx.notify();
    }

    /// Answer a window close waiting on this tab, if one is.
    pub(crate) fn answer_window_close(&mut self, close: bool, cx: &mut Context<Self>) {
        if let Some(answer) = self.window_close_answer.take() {
            answer(close, cx);
        }
    }

    /// Ask before the window closes on unsaved changes (module docs of the tab).
    pub(crate) fn ask_on_window_close(
        &mut self,
        answer: workspace::WindowCloseAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.dirty {
            answer(true, cx);
            return;
        }
        self.window_close_answer = Some(answer);
        self.ask_before_closing(window, cx);
    }

    /// The row that opened with `key`.
    fn row_by_key(&self, key: &str) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| !row.added && row.original_key == key)
    }

    /// The row with this stable id.
    fn row_mut_by_id(&mut self, row_id: &str) -> Option<&mut Row> {
        self.rows.iter_mut().find(|row| row.id == row_id)
    }

    /// Close this editor's own tab — after a save landed, or on Discard — without
    /// asking again, and hand the keyboard back to where it was when the tab opened.
    fn close_own_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor_id = cx.entity_id();
        let return_focus = self.return_focus.take();
        let return_tab = self.return_tab.take();
        if let Some(workspace) = self.workspace.upgrade() {
            let pane = workspace.read(cx).center_pane().clone();
            pane.update(cx, |pane, cx| pane.close_tab(editor_id, cx));
            return_to(&workspace, return_focus, return_tab, window, cx);
        }
    }

    /// The tab is about to close through the pane (its close button or `CloseTab`):
    /// once it is gone, the tab and the keyboard go back to where they were when it
    /// opened — the pane would otherwise leave the keyboard on fields that no longer
    /// exist. Deferred: the pane is mid-update while it asks.
    pub(crate) fn return_after_pane_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let return_focus = self.return_focus.take();
        let return_tab = self.return_tab.take();
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            if let Some(workspace) = workspace.upgrade() {
                return_to(&workspace, return_focus, return_tab, window, cx);
            }
        });
    }
}

/// Bring `return_tab` back to the front when it is still open, and put the keyboard on
/// `return_focus` — or on the workspace when nothing was focused at open.
fn return_to(
    workspace: &Entity<Workspace>,
    return_focus: Option<FocusHandle>,
    return_tab: Option<EntityId>,
    window: &mut Window,
    cx: &mut App,
) {
    let pane = workspace.read(cx).center_pane().clone();
    pane.update(cx, |pane, cx| {
        if let Some(index) =
            return_tab.and_then(|tab| pane.item_ids().iter().position(|id| *id == tab))
        {
            pane.set_active_index(index, cx);
        }
    });
    let handle = return_focus.unwrap_or_else(|| workspace.read(cx).focus_handle(cx));
    window.focus(&handle, cx);
}

impl EnvEditor {
    /// The `env_editor::Save` handler: what its button and any key binding over
    /// [`EDITOR_CONTEXT`] dispatch.
    fn on_save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    /// `workspace::Save` (Ctrl+S in the app's keymap) while the keyboard is in this tab:
    /// the tab saves itself, the way a request tab does.
    fn on_workspace_save(
        &mut self,
        _: &pustman_actions::workspace::Save,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save(window, cx);
    }
}

/// Watch every field one row holds: each change re-derives the dirty dot and the filter.
fn watch_row(row: &Row, cx: &mut Context<EnvEditor>) {
    let fields = [
        Some(&row.key_input),
        row.shared_input.as_ref(),
        row.local_input.as_ref(),
        row.secret_input.as_ref(),
        Some(&row.description_input),
    ];
    for field in fields.into_iter().flatten() {
        EnvEditor::watch_field(field, cx);
    }
}

/// One row of the table: the variable's fields, prefilled from the file and the local
/// store, with the two value fields a secret row never gets and the masked keychain field
/// it gets instead. `index` is the row's position at load — its stable identity (module
/// docs); `secrets` is the open-time keychain read (module docs).
fn build_row(
    variable: &Variable,
    index: usize,
    scope_id: &str,
    local_values: &[LocalValue],
    secrets: &[SecretSnapshot],
    window: &mut Window,
    cx: &mut Context<EnvEditor>,
) -> Row {
    let secret = variable.kind == VariableKind::Secret;
    let local_value = local_values
        .iter()
        .find(|value| value.scope_id == scope_id && value.key == variable.key)
        .map(|value| value.value.clone());
    // What the keychain read found — never the value a hand edit or an import may have
    // smuggled into the file, which is dropped here (REQ-VAR-SHARE-02). The field opens
    // on the stored value only when there is one, and only then does clearing it mean
    // "remove it" (module docs).
    let (secret_opened_value, secret_entry_key) = match secrets
        .iter()
        .find(|snapshot| snapshot.key == variable.key)
        .map(|snapshot| &snapshot.state)
    {
        Some(SecretState::Found(value)) => (Some(value.clone()), Some(variable.key.clone())),
        _ => (None, None),
    };
    let id = format!("{scope_id}:row:{index}");
    let secret_input = secret.then(|| {
        secret_values::make_secret_field(
            secret_opened_value
                .as_ref()
                .map(|value| value.expose())
                .unwrap_or_default(),
            window,
            cx,
        )
    });
    Row {
        id,
        original_key: variable.key.clone(),
        added: false,
        key_input: make_field(KEY_PLACEHOLDER, &variable.key, window, cx),
        // A value a hand edit or an import left on a secret is dropped here — it reaches
        // neither a field nor the display (REQ-VAR-SHARE-02).
        shared_input: (!secret).then(|| {
            make_field(
                VALUE_PLACEHOLDER,
                variable.value.as_deref().unwrap_or_default(),
                window,
                cx,
            )
        }),
        local_input: (!secret).then(|| {
            make_field(
                VALUE_PLACEHOLDER,
                local_value.as_deref().unwrap_or_default(),
                window,
                cx,
            )
        }),
        secret_input,
        secret_opened_value,
        secret_draft: None,
        secret_entry_key,
        kind: variable.kind,
        enabled: variable.enabled,
        description_input: make_field(
            DESCRIPTION_PLACEHOLDER,
            variable.description.as_deref().unwrap_or_default(),
            window,
            cx,
        ),
        extra: variable.extra.clone(),
        type_focus: cx.focus_handle().tab_stop(true),
        delete_focus: cx.focus_handle().tab_stop(true),
    }
}

/// Set read-only on every field one row holds — the key and description fields and
/// whichever value fields its kind keeps (REQ-WSP-04): a read-only workspace takes no
/// typing, so nothing accumulates behind the save it refuses anyway. The fields are
/// built (and re-built on a kind flip) wherever rows are, so the push runs there too.
fn set_row_read_only(row: &Row, read_only: bool, cx: &mut App) {
    let mut fields = vec![row.key_input.clone(), row.description_input.clone()];
    fields.extend(row.shared_input.clone());
    fields.extend(row.local_input.clone());
    fields.extend(row.secret_input.clone());
    for field in fields {
        field.update(cx, |field, cx| field.set_read_only(read_only, cx));
    }
}

/// One empty-or-prefilled field, in the tab order (`response_viewer::cookie_form`'s
/// `make_field` does the same).
fn make_field(
    placeholder: &'static str,
    text: &str,
    window: &mut Window,
    cx: &mut Context<EnvEditor>,
) -> Entity<TextInput> {
    let style = if placeholder == DESCRIPTION_PLACEHOLDER {
        FieldStyle::Description
    } else {
        FieldStyle::Content
    };
    let field = cx.new(|cx| {
        let field =
            TextInput::new(window, cx).with_placeholder(SharedString::new_static(placeholder));
        match style {
            FieldStyle::Content => field.with_content_font(),
            FieldStyle::Description => field
                .with_text_size(TextSize::Small)
                .with_text_color(Color::Muted),
        }
    });
    // `text_input`'s handle defaults to not being a tab stop; every field belongs in the
    // tab order (keyboard-first).
    field.read(cx).focus_handle(cx).tab_stop(true);
    if !text.is_empty() {
        field.update(cx, |field, cx| field.set_text(text, cx));
    }
    field
}

/// A child element id under `base`: a stable, frame-unique identity for an element that
/// carries a control or a tooltip (`response_viewer`'s `child_id` shape — that one is
/// module-private to that crate).
fn child_id(base: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::from((base.clone(), name))
}

/// The kind word a row's "Kind" cell shows.
fn kind_word(kind: VariableKind) -> &'static str {
    match kind {
        VariableKind::Default => "Default",
        VariableKind::Secret => "Secret",
    }
}

/// The scope as it is right now (module docs): the item through `workspace_store`, the
/// local values through the store, and the file fingerprint — all read off the
/// foreground. `captured` is what the wire installed: the rows the editor opens on when
/// no current copy can be read, with saving blocked unless the item has never been
/// written.
fn read_scope(
    workspace_root: &Path,
    captured: &EditTarget,
    workspace_id: &str,
    captured_locals: Vec<LocalValue>,
    store: &Mutex<LocalStore>,
    secret_store: Option<&Arc<dyn SecretStore>>,
) -> OpenedScope {
    let (local_values, locals_notice) = match read_local_values(store, workspace_id) {
        Ok(local_values) => (local_values, None),
        Err(error) => (
            captured_locals,
            Some(SharedString::from(format!(
                "{LOCALS_UNVERIFIED_PREFIX}{error}"
            ))),
        ),
    };
    let mut opened = match read_current(workspace_root, captured) {
        Ok((target, fingerprint)) => OpenedScope {
            target,
            local_values,
            fingerprint,
            notice: locals_notice,
            save_blocked: false,
            secrets: Vec::new(),
        },
        Err(reason) => {
            // The captured rows are shown as a reference only (module docs): there is
            // nothing safe to write over. A never-written item reaches here only when the
            // re-read itself failed — the workspace could not be read, or a file for it
            // appeared and vanished again — so it is blocked too: its save would run with
            // no staleness check at all.
            let save_blocked = true;
            let notice = SharedString::from(format!(
                "{reason} Saving is disabled so nothing is overwritten or brought back."
            ));
            OpenedScope {
                target: captured.clone(),
                local_values,
                fingerprint: None,
                notice: Some(join_notices(Some(notice), locals_notice)),
                save_blocked,
                secrets: Vec::new(),
            }
        }
    };
    // The secret rows' keychain state (module docs): read for whichever scope the editor
    // opens on — the fresh copy or, when there is none, the captured one.
    let (secrets, secret_notice) = read_secrets(
        secret_store,
        workspace_id,
        opened.target.scope_id(),
        opened.target.variables(),
    );
    opened.secrets = secrets;
    opened.notice = match (opened.notice.take(), secret_notice) {
        (None, None) => None,
        (notice, secret_notice) => Some(join_notices(notice, secret_notice)),
    };
    opened
}

/// Two open-time messages as one inline notice, so neither hides the other.
fn join_notices(first: Option<SharedString>, second: Option<SharedString>) -> SharedString {
    match (first, second) {
        (Some(first), Some(second)) => SharedString::from(format!("{first} {second}")),
        (first, second) => first.or(second).unwrap_or_default(),
    }
}

/// The secret rows' keychain state as the open-time read found it (module docs), and why
/// any of it could not be read — one inline message naming every key that failed. Runs
/// where the caller runs: off the foreground.
fn read_secrets(
    secret_store: Option<&Arc<dyn SecretStore>>,
    workspace_id: &str,
    scope_id: &str,
    variables: &[Variable],
) -> (Vec<SecretSnapshot>, Option<SharedString>) {
    let mut snapshots = Vec::new();
    let mut failures = Vec::new();
    for variable in variables
        .iter()
        .filter(|variable| variable.kind == VariableKind::Secret)
    {
        let snapshot =
            secret_values::read_secret(secret_store, workspace_id, scope_id, &variable.key);
        if let SecretState::Unreadable(reason) = &snapshot.state {
            failures.push(format!("`{}`: {reason}", variable.key));
        }
        snapshots.push(snapshot);
    }
    if failures.is_empty() {
        (snapshots, None)
    } else {
        (
            snapshots,
            Some(SharedString::from(format!(
                "{SECRET_READ_PREFIX}{}",
                failures.join("; ")
            ))),
        )
    }
}

/// A key that cannot be named in the OS keychain is a refused save, said the way every
/// other refusal is (the reason names the key, never a value).
fn secret_write_failure(error: SecretError) -> SharedString {
    SharedString::from(format!("{SAVE_FAILURE_PREFIX}{error}"))
}

/// The scope's current copy and the file bytes a save re-checks (module docs), or why
/// there is no current copy — which the caller answers with a refused save rather than
/// the captured rows.
fn read_current(
    workspace_root: &Path,
    captured: &EditTarget,
) -> Result<(EditTarget, Option<Vec<u8>>), SharedString> {
    // The captured path is read first when the current copy is expected at the same
    // place: the earlier read is the safer fingerprint, because a write racing the
    // workspace scan then fails the save's check instead of passing it.
    let captured_bytes = match captured.file_path() {
        Some(relative) => read_file_state(&workspace_root.join(relative))
            .map_err(|error| unreadable(&format!("the file could not be read — {error}")))?,
        // An item that has never been written has no file to read.
        None => None,
    };
    let snapshot = workspace_store::open(workspace_root)
        .map_err(|error| unreadable(&format!("the workspace could not be read — {error}")))?;
    let problem = snapshot.problems.iter().find(|problem| {
        captured
            .file_path()
            .is_some_and(|path| problem.path == path)
    });
    let Some(item) = captured
        .item_id()
        .and_then(|id| snapshot.items.get(&id))
        .cloned()
    else {
        if captured.file_path().is_none() {
            // Never written: there is no file to be stale about, so the captured rows
            // are the truth and a save creates the file.
            return Ok((captured.clone(), None));
        }
        return Err(refusal_reason(problem));
    };
    let target = EditTarget::new(item).map_err(|error| unreadable(&error.to_string()))?;
    let fresh_path = match target.file_path() {
        Some(fresh_path) => fresh_path.to_path_buf(),
        // `workspace_store::open` gives every item a file; without one there is nothing
        // to check and the save writes where the item says.
        None => return Ok((target, None)),
    };
    let fingerprint = if captured.file_path() == Some(fresh_path.as_path()) {
        captured_bytes
    } else {
        // The file moved since the wire captured it (or was never captured): the
        // fingerprint comes from the fresh item's own path (module docs).
        read_file_state(&workspace_root.join(&fresh_path))
            .map_err(|error| unreadable(&format!("the file could not be read — {error}")))?
    };
    let Some(fingerprint) = fingerprint else {
        // The file vanished between the scan and this read: there is no current copy to
        // save over either.
        return Err(refusal_reason(None));
    };
    Ok((target, Some(fingerprint)))
}

/// The message a scope that cannot be re-read opens with (module docs).
fn unreadable(reason: &str) -> SharedString {
    SharedString::from(format!("{UNREADABLE_SCOPE_PREFIX}{reason}"))
}

/// Why there is no current copy of the scope: the problem [`workspace_store`] reported
/// for its file, or the plain "it is gone" when it reported none.
fn refusal_reason(problem: Option<&ItemProblem>) -> SharedString {
    let detail = match problem.map(|problem| &problem.kind) {
        Some(ItemProblemKind::ConflictMarkers) => "the file has merge-conflict markers",
        Some(ItemProblemKind::InvalidJson { .. }) => "the file is not valid JSON",
        Some(ItemProblemKind::DuplicateId { .. }) => "several files carry this item's id",
        None => "the file is gone from disk or no longer holds these variables",
    };
    unreadable(detail)
}

/// The file's current bytes, or [`None`] when it does not exist: the fingerprint a save
/// compares against (module docs).
fn read_file_state(path: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(anyhow::anyhow!("the file could not be read: {error}")),
    }
}

/// The scope's local values as the store holds them right now.
fn read_local_values(
    store: &Mutex<LocalStore>,
    workspace_id: &str,
) -> anyhow::Result<Vec<LocalValue>> {
    let store_guard = lock_store(store)?;
    Ok(store_guard.local_values().list(workspace_id)?)
}

/// Write one save off the foreground (module docs): the keychain's sets first, then the
/// local values, then the staleness check and the shared file — the file is the commit
/// point — and only after it has landed the keychain's removals. Returns the file it
/// wrote and any removal that could not run (at worst an orphaned entry, never a lost
/// one).
fn persist_scope(plan: SavePlan, store: Arc<Mutex<LocalStore>>) -> Result<Written, SaveFailure> {
    // 0. The staleness re-read (module docs): a refused save writes nothing anywhere —
    // no keychain entry, no local value, no file.
    if let Some(relative) = &plan.file_path {
        let current = read_file_state(&plan.root.join(relative))
            .map_err(|error| SaveFailure(format!("{UNREADABLE_MESSAGE}{error}")))?;
        if current != plan.fingerprint {
            return Err(SaveFailure(CHANGED_ON_DISK_MESSAGE.to_string()));
        }
    }
    // 1. The keychain's sets (module docs), each keeping the value it replaces so a later
    // failure can put it back.
    let mut applied: Vec<AppliedChange> = Vec::new();
    for change in &plan.collected.secret_sets {
        match apply_backed_up(change, &plan) {
            Ok(applied_change) => applied.push(applied_change),
            Err(error) => {
                let restores_failed = rollback_applied(&plan, &applied);
                let note = landed_note(
                    (!applied.is_empty()).then(|| keychain_note(&restores_failed)),
                    None,
                );
                let tail = if applied.is_empty() {
                    SECRET_SET_FAILED_MESSAGE
                } else {
                    SECRET_SET_FAILED_REST_MESSAGE
                };
                return Err(SaveFailure(format!("{note}; {tail}{error}")));
            }
        }
    }
    // 2. The local values.
    let mut locals_touched = 0usize;
    if let Err(error) = write_locals(&plan, &store, &mut locals_touched) {
        let restores_failed = rollback_applied(&plan, &applied);
        let note = landed_note(
            (!applied.is_empty()).then(|| keychain_note(&restores_failed)),
            (locals_touched > 0).then(|| LOCALS_PARTIAL_NOTE.to_string()),
        );
        return Err(SaveFailure(format!(
            "{note}; {LOCALS_FAILED_MESSAGE}{error}"
        )));
    }
    // 3. The staleness check again: the keychain writes above can wait on an OS prompt,
    // so a write landing meanwhile is caught here rather than overwritten. Only the
    // instant between this read and the write below stays unchecked.
    if let Some(relative) = &plan.file_path
        && read_file_state(&plan.root.join(relative)).ok().as_ref() != Some(&plan.fingerprint)
    {
        let restores_failed = rollback_applied(&plan, &applied);
        let note = landed_note(
            (!applied.is_empty()).then(|| keychain_note(&restores_failed)),
            (locals_touched > 0).then(|| LOCALS_SAVED_NOTE.to_string()),
        );
        return Err(SaveFailure(format!(
            "{note}; {CHANGED_WHILE_SAVING_MESSAGE}"
        )));
    }
    // 4. The shared file (module docs): the commit point.
    let file = match workspace_store::save_item(&plan.root, &plan.item) {
        Ok(file) => file,
        Err(error) => {
            let restores_failed = rollback_applied(&plan, &applied);
            let note = landed_note(
                (!applied.is_empty()).then(|| keychain_note(&restores_failed)),
                (locals_touched > 0).then(|| LOCALS_SAVED_NOTE.to_string()),
            );
            return Err(SaveFailure(format!("{note}; {FILE_FAILED_MESSAGE}{error}")));
        }
    };
    // 5. The keychain's removals (module docs): only now, after the commit point. A
    // removal that fails leaves at worst an orphaned entry and is reported as a warning
    // rather than failing a save that has already landed.
    let mut warnings = Vec::new();
    for change in &plan.collected.secret_removes {
        if let Err(error) = apply_change(change, &plan) {
            warnings.push(format!("{REMOVE_FAILED_MESSAGE}{error}"));
        }
    }
    Ok(Written {
        file,
        warning: (!warnings.is_empty()).then(|| warnings.join(" ")),
    })
}

/// One keychain change against the store this save was given (module docs): a save with
/// keychain changes is refused before it starts when none is connected, and reaching this
/// is a bug that must fail loudly rather than drop the value.
fn apply_change(change: &SecretChange, plan: &SavePlan) -> Result<(), SecretError> {
    match plan.secret_store.as_ref() {
        Some(secret_store) => change.apply(secret_store),
        None => Err(SecretError::BackendUnavailable {
            reason: secret_values::NOT_CONNECTED.to_string(),
        }),
    }
}

/// [`apply_change`] for a set: it also keeps the value it replaces, so a save that fails
/// later can restore it (module docs).
fn apply_backed_up(change: &SecretChange, plan: &SavePlan) -> Result<AppliedChange, SecretError> {
    match plan.secret_store.as_ref() {
        Some(secret_store) => AppliedChange::apply(change, secret_store),
        None => Err(SecretError::BackendUnavailable {
            reason: secret_values::NOT_CONNECTED.to_string(),
        }),
    }
}

/// Put the keychain's applied sets back after a failure (module docs), and say which keys
/// could not go back. With no store connected every one of them counts as unrestorable.
fn rollback_applied(plan: &SavePlan, applied: &[AppliedChange]) -> Vec<SecretKey> {
    match plan.secret_store.as_ref() {
        Some(secret_store) => secret_values::rollback(secret_store, applied),
        None => applied.iter().map(|change| change.key().clone()).collect(),
    }
}

/// The local values part of one save: the clears first, then the writes, counting what
/// lands so a failure partway through can say so (module docs).
fn write_locals(
    plan: &SavePlan,
    store: &Mutex<LocalStore>,
    touched: &mut usize,
) -> anyhow::Result<()> {
    let store_guard = lock_store(store)?;
    for key in &plan.collected.local_clears {
        store_guard
            .local_values()
            .delete(&plan.workspace_id, &plan.scope_id, key)?;
        *touched += 1;
    }
    for local in &plan.collected.local_writes {
        store_guard.local_values().insert(local)?;
        *touched += 1;
    }
    Ok(())
}

/// What [`landed_note`] says about the keychain after a failure rolled the sets back
/// (module docs): every overwritten value restored, or the variable keys — never the
/// values — whose restore failed.
fn keychain_note(restores_failed: &[SecretKey]) -> String {
    if restores_failed.is_empty() {
        KEYCHAIN_RESTORED_NOTE.to_string()
    } else {
        let keys = restores_failed
            .iter()
            .map(|key| format!("`{}`", key.variable_key()))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{KEYCHAIN_MAY_HOLD_NOTE}{keys}")
    }
}

/// What the failure message says landed and what was undone (module docs): every message
/// is built from exactly this — never a claim about a part that did not run. It carries
/// keys and counts only, never a value.
fn landed_note(keychain: Option<String>, locals: Option<String>) -> String {
    match (keychain, locals) {
        (None, None) => "Nothing was saved".to_string(),
        (Some(keychain), None) => keychain,
        (None, Some(locals)) => locals,
        (Some(keychain), Some(locals)) => format!("{keychain} and {locals}"),
    }
}

/// The store handle: a poisoned lock is an error, never a panic (the shape
/// `selector::persist_selection` uses for the same shared store).
fn lock_store(store: &Mutex<LocalStore>) -> anyhow::Result<MutexGuard<'_, LocalStore>> {
    store
        .lock()
        .map_err(|_| anyhow::anyhow!("the local store was left mid-operation by a failed task"))
}

/// Wire the editor to `env_editor::Open` and `environment::EditSecret`: open it
/// over the active workspace with the [`EnvEditorInputs`] the app's wire installed, the
/// second with the cursor in the secret row it names.
pub fn init(cx: &mut App) {
    cx.on_action(open_env_editor);
    cx.on_action(open_env_editor_on_secret);
}

/// `env_editor::Open`: the editor with no particular row to aim at — or, with `add`
/// set, with a new row for that name (module docs).
fn open_env_editor(action: &Open, cx: &mut App) {
    let aim = match &action.add {
        Some(name) => Aim::Add {
            name: name.clone(),
            secret: action.secret,
            ticket: action.ticket,
        },
        None => Aim::Nothing,
    };
    open_editor(aim, cx);
}

/// What an open aims the cursor at.
enum Aim {
    /// Nothing in particular: the tab itself takes the keyboard.
    Nothing,
    /// One secret row's masked value field.
    Secret(String),
    /// A new row for `name`, or the row already carrying it.
    Add {
        name: String,
        secret: bool,
        ticket: Option<u64>,
    },
}

impl Aim {
    /// Aim `editor` — the tab just opened or activated — at this.
    fn apply(
        &self,
        editor: &Entity<EnvEditor>,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        match self {
            Aim::Nothing => {
                let handle = editor.read(cx).focus_handle.clone();
                window.focus(&handle, cx);
            }
            Aim::Secret(name) => aim_at_secret(editor, workspace, name, window, cx),
            Aim::Add {
                name,
                secret,
                ticket,
            } => {
                editor.update(cx, |editor, cx| {
                    editor.add_or_aim(name, *secret, *ticket, window, cx)
                });
                // Only a name nothing resolves is added, so a disabled row it lands on
                // is the reason it does not resolve: a value typed there is skipped too.
                if let Some(scope) = disabled_in(editor, name, cx) {
                    let message = disabled_row_message(&scope);
                    workspace.show_toast(message, Severity::Warning, None, cx);
                }
            }
        }
    }
}

/// `environment::EditSecret`: the editor with the cursor in `action.name`'s
/// secret value field — the `UnresolvedSecret` panel's "Set <name>" button's door. The
/// name is a lookup key and is never displayed here ([`NO_SECRET_ROW_MESSAGE`]).
fn open_env_editor_on_secret(action: &EditSecret, cx: &mut App) {
    open_editor(Aim::Secret(action.name.clone()), cx);
}

impl EnvEditor {
    /// Whether this tab edits `scope_id` of `workspace_id`.
    pub(crate) fn is_scope(&self, workspace_id: &str, scope_id: &str) -> bool {
        self.workspace_id == workspace_id && self.target.scope_id() == scope_id
    }

    /// The environment this tab edits was renamed from the sidebar: the tab takes
    /// its new name and file. The file's new bytes become what a save re-checks only when
    /// this tab had read the file exactly as it was before the rename — a tab that was
    /// already out of date stays out of date, and its save is still refused.
    pub(crate) fn follow_rename(
        &mut self,
        scope_id: &str,
        renamed: &Item,
        before: Option<&[u8]>,
        after: Option<Vec<u8>>,
        cx: &mut Context<Self>,
    ) {
        if self.target.scope_id() != scope_id {
            return;
        }
        self.target.label = renamed.name();
        self.target.item = renamed.clone();
        if self.fingerprint.as_deref() == before {
            self.fingerprint = after;
        }
        cx.notify();
    }
}

/// The variables tab already open on this scope in `workspace`'s center pane, if any —
/// one tab per scope (module docs).
fn tab_for_scope(
    workspace: &Workspace,
    workspace_id: &str,
    scope_id: &str,
    cx: &App,
) -> Option<Entity<EnvEditor>> {
    open_editors(workspace, cx).into_iter().find(|editor| {
        let editor = editor.read(cx);
        editor.workspace_id == workspace_id && editor.target.scope_id() == scope_id
    })
}

/// Every variables tab open in `workspace`'s center pane, in tab order.
pub(crate) fn open_editors(workspace: &Workspace, cx: &App) -> Vec<Entity<EnvEditor>> {
    workspace
        .center_pane()
        .read(cx)
        .items()
        .filter_map(|item| item.to_any_view().downcast::<EnvEditor>().ok())
        .collect()
}

/// Activate `editor`'s tab, then aim it — the one door both an already-open tab and a
/// freshly read one go through.
fn show_tab(
    editor: &Entity<EnvEditor>,
    aim: &Aim,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let pane = workspace.center_pane().clone();
    // `add_tab_item` of an item the pane already holds activates its tab instead of
    // opening a second one (one tab per item).
    pane.update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
    aim.apply(editor, workspace, window, cx);
}

/// Open the editor in the active window as a tab: activate the tab already open
/// on the installed scope, or read the scope as it is on disk and in the local store
/// (module docs), off the foreground, and open a tab over it — with the cursor where
/// `aim` says. The dispatch happens inside the window's own update and a
/// window cannot be updated while it is on the update stack, so the open is deferred —
/// the shape [`super::quick_look`]'s opener uses for the same situation.
fn open_editor(aim: Aim, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    cx.defer(move |cx| {
        let prepared = window_handle.update(cx, |root, window, cx| {
            let Ok(workspace_handle) = root.downcast::<Workspace>() else {
                return None;
            };
            // Cloned out before the workspace update borrows `cx` again.
            let inputs = match cx.try_global::<EnvEditorInputs>().cloned() {
                Some(inputs) => inputs,
                None => {
                    let workspace = workspace_handle.downgrade();
                    if workspace
                        .update(cx, |workspace, cx| {
                            // Errors reach the user: an editor that cannot save would
                            // edit nothing without saying why.
                            workspace.show_toast(NOT_WIRED_MESSAGE, Severity::Error, None, cx);
                        })
                        .is_err()
                    {
                        // Handled: the workspace went away with its window.
                    }
                    return None;
                }
            };
            let inputs = match &aim {
                Aim::Secret(name) => secret_scope(inputs, name, cx),
                Aim::Nothing | Aim::Add { .. } => inputs,
            };
            // One tab per scope: an open tab is activated and aimed, never read again —
            // its unsaved edits are the user's.
            if let Some(editor) = tab_for_scope(
                workspace_handle.read(cx),
                &inputs.workspace_id,
                inputs.target.scope_id(),
                cx,
            ) {
                workspace_handle.update(cx, |workspace, cx| {
                    show_tab(&editor, &aim, workspace, window, cx)
                });
                return None;
            }
            let return_focus = window.focused(cx);
            let return_tab = workspace_handle
                .read(cx)
                .center_pane()
                .read(cx)
                .active_item()
                .map(|item| item.entity_id());
            Some((workspace_handle, inputs, (return_focus, return_tab)))
        });
        let Ok(Some((workspace_handle, inputs, (return_focus, return_tab)))) = prepared else {
            // Handled: the window closed between the keystroke and this callback, the
            // tab was already open, or there was nothing wired to open (the toast above
            // already said so).
            return;
        };
        let workspace = workspace_handle.downgrade();
        // The keychain the secret rows' values live in (module docs), read on the
        // foreground and carried into the read that runs off it.
        let secret_store = secret_values::store(cx);
        // Shadowed into the task so the read runs against its own copies.
        let workspace_root = inputs.workspace_root.clone();
        let target = inputs.target.clone();
        let workspace_id = inputs.workspace_id.clone();
        let captured_locals = inputs.local_values.clone();
        let store = Arc::clone(&inputs.store);
        cx.spawn(async move |cx| {
            let opened = cx
                .background_spawn(async move {
                    read_scope(
                        &workspace_root,
                        &target,
                        &workspace_id,
                        captured_locals,
                        &store,
                        secret_store.as_ref(),
                    )
                })
                .await;
            if window_handle
                .update(cx, |_, window, cx| {
                    workspace_handle.update(cx, |workspace_handle, cx| {
                        // A second open of the same scope may have landed while this
                        // one read: the tab it opened wins and this read is dropped.
                        let editor = match tab_for_scope(
                            workspace_handle,
                            &inputs.workspace_id,
                            inputs.target.scope_id(),
                            cx,
                        ) {
                            Some(editor) => editor,
                            None => cx.new(|cx| {
                                let mut editor =
                                    EnvEditor::new(inputs, opened, workspace, window, cx);
                                editor.return_focus = return_focus;
                                editor.return_tab = return_tab;
                                editor
                            }),
                        };
                        show_tab(&editor, &aim, workspace_handle, window, cx);
                    });
                })
                .is_err()
            {
                // Handled: the window closed while the scope was being read; there is
                // no workspace left to open the editor in.
            }
        })
        .detach();
    });
}

/// The warning for a value typed into a row a send skips because it is disabled.
/// Short enough for one toast line: a toast truncates and soon goes.
fn disabled_row_message(scope: &str) -> String {
    format!("Disabled in {scope}: enable it to send it.")
}

/// The scope `editor` edits, when its row for `name` is disabled there.
fn disabled_in(editor: &Entity<EnvEditor>, name: &str, cx: &App) -> Option<String> {
    let editor = editor.read(cx);
    editor
        .row_by_key(name)
        .is_some_and(|row| !row.enabled)
        .then(|| editor.target.label().to_string())
}

/// Put the cursor in `name`'s secret value field in the editor just shown. A
/// name this scope has no secret row for is said out loud — the "Set <name>" button
/// promised this row (AGENTS.md: errors reach the user) — with a message that names
/// neither the key nor any value: the button that dispatched this already names the key,
/// and a crafted key never reaches a message (AGENTS.md › Security).
fn aim_at_secret(
    editor: &Entity<EnvEditor>,
    workspace: &mut Workspace,
    name: &str,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(field) = editor.read(cx).secret_value_field(name) else {
        let handle = editor.read(cx).focus_handle.clone();
        window.focus(&handle, cx);
        workspace.show_toast(NO_SECRET_ROW_MESSAGE, Severity::Error, None, cx);
        return;
    };
    let handle = field.read(cx).focus_handle(cx);
    window.focus(&handle, cx);
    // A disabled row is skipped when the send resolves the name, so the value typed here
    // is not the one a send uses: say where it comes from instead.
    if let Some(scope) = disabled_in(editor, name, cx) {
        let message = disabled_row_message(&scope);
        workspace.show_toast(message, Severity::Warning, None, cx);
    }
}
