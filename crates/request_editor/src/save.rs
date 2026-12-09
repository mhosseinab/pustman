//! Saving the active request to its file (`Ctrl-S` / `Cmd-S`, REQ-WSP-01).
//!
//! `workspace::Save` writes the tab's draft — an [`api_model::HttpRequest`] or a GraphQL
//! request; both editors share this one path ([`save_tab`]) — through
//! [`workspace_store::save_item`], the workspace format's deterministic, atomic write
//! (REQ-WSP-02), on a background task, and clears the tab's dirty dot (REQ-UI-02) with
//! exactly the draft that landed: an edit typed while the write ran keeps the tab dirty.
//! A write that cannot land reports a toast naming the file and the reason
//! (AGENTS.md › errors reach the user).
//!
//! **The disk says where a request lives.** A save does not trust any cached
//! placement. On the background task it reads the workspace at the folder its window has
//! open ([`workspace_store::open`]), finds the request by id and writes it to the file it
//! occupies *now* — wherever a `git pull`, a file manager or the collections tree moved or
//! renamed it ([`resolve_and_write`]). When the workspace no longer holds the id:
//! - the tab had a file in that folder: it is gone; the tab is flagged, says so, and
//!   nothing is written (no orphan);
//! - it never had one there: the "Save to…" picker `collections_panel` registers asks
//!   where ([`register_untitled_saver`]), and the tab becomes the picked file's tab.
//!
//! A name the tab did not change follows the file's: a rename elsewhere wins, so the save
//! does not rename the file back.
//!
//! **One write queue.** The resolve-then-write runs on the collections tree's one write
//! queue ([`register_save_queue`]), so a tree create, rename, move or delete never lands
//! between the read and the write. A window without a tree runs it on its own task.
//!
//! **One write at a time per tab.** A press while a save is in flight marks "save again"
//! instead of starting a second one; when the save lands the tab saves once more if its
//! draft moved on. A write is never cancelled: it runs to completion, so a rename cannot
//! be cut in half.
//!
//! **Only the request that has the keyboard saves.** `workspace::Save` is bound in the
//! `Workspace` context and reaches the handler even while a dock panel, a modal or a
//! picker holds focus, so the handler checks the active editor's focus before it writes
//! (see [`init`]).
//!
//! The [`RequestFiles`] registry is for display only: the location line and whether a
//! tab had a file in a folder. It never chooses where a save writes — except in a window
//! without workspace wiring (a bare test window: the app gives every window its
//! [`WorkspaceOpen`]), which has no folder to read and saves to the placement installed
//! for it ([`install`]).
//!
//! `Decision:` the `workspace::Save` handler is registered app-level ([`init`] →
//! `App::on_action`), the shape [`crate::new_request`] uses for `workspace::NewRequest`.
//! Like `new_request`'s `focus_url_bar`, the handler routes to the request tab that is
//! active in the active window, and the focus check above stands in for the dispatch an
//! element-level handler would have had.
//!
//! `Decision:` the in-flight marker lives in [`PendingWrites`], keyed by the editor's
//! [`gpui::EntityId`] — the [`crate::send`] `SendOwner` shape. The table is empty between
//! writes, so nothing accumulates as tabs open and close.
//!
//! `Decision:` a failed write ends the save cycle. The user is told and the tab stays
//! dirty for them to try again; a "save again" marked before the failure is dropped.
//!
//! `Decision:` the save task is `.detach()`ed, not stored on the editor: a write the user
//! asked for must land even if the tab closes while it runs.
//!
//! `Decision:` [`show_toast`] is this crate's copy of the deferred
//! `Workspace::show_toast` reach-through `response_viewer`'s body save runs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use api_model::{ItemId, Request};
use gpui::{
    AnyWindowHandle, App, Context, EntityId, Focusable, Global, Subscription, WeakEntity, Window,
};
use pustman_actions::workspace::Save;
use ui::prelude::*;
use workspace::{Workspace, WorkspaceOpen, WorkspaceOpenEvent};
use workspace_store::{Item, ItemBody, WorkspaceSnapshot};

use crate::RequestEditor;
use crate::graphql_editor::GraphQlEditor;
use crate::literal_secret_confirm;

/// Where one request lives on disk: the workspace root and the [`Item`] placement the
/// workspace store read or wrote it at (REQ-WSP-01/03).
#[derive(Clone)]
pub struct RequestFile {
    pub root: PathBuf,
    pub item: Item,
}

/// Every request file the app has seen, for display (the module docs).
///
/// A plain list, not a map: [`file_for`] matches one by the id inside the item, so a map
/// would need the very id extraction it would then be keyed by.
pub struct RequestFiles(Vec<RequestFile>);

impl Global for RequestFiles {}

/// Install `files` as the request files the app knows — a test's door in, and the save
/// target of a window without workspace wiring (the module docs).
pub fn install(files: impl IntoIterator<Item = RequestFile>, cx: &mut App) {
    cx.set_global(RequestFiles(files.into_iter().collect()));
}

/// Where the app last saw the request `id`, in any folder.
pub fn file_for(id: &ItemId, cx: &App) -> Option<RequestFile> {
    cx.try_global::<RequestFiles>().and_then(|files| {
        files
            .0
            .iter()
            .find(|file| file.item.id() == Some(*id))
            .cloned()
    })
}

/// Where the app last saw the request `id` in the workspace at `root` (any folder when
/// `root` is unknown). Display only: a save reads the disk instead.
pub fn file_in(id: &ItemId, root: Option<&Path>, cx: &App) -> Option<RequestFile> {
    let Some(root) = root else {
        return file_for(id, cx);
    };
    cx.try_global::<RequestFiles>().and_then(|files| {
        files
            .0
            .iter()
            .find(|file| file.root == root && file.item.id() == Some(*id))
            .cloned()
    })
}

/// What `window` has open.
enum WindowFolder {
    /// No workspace wiring at all — a bare test window.
    NoWiring,
    /// Wired, but no folder is open.
    NoFolder,
    Folder(PathBuf),
}

fn window_folder(window: &Window, cx: &App) -> WindowFolder {
    let opener = window
        .root::<Workspace>()
        .flatten()
        .and_then(|workspace| WorkspaceOpen::for_window(workspace.entity_id(), cx));
    match opener {
        None => WindowFolder::NoWiring,
        Some(opener) => match opener.read(cx).root() {
            Some(root) => WindowFolder::Folder(root.to_path_buf()),
            None => WindowFolder::NoFolder,
        },
    }
}

/// The folder `window`'s workspace has open, if it has one.
pub(crate) fn window_root(window: &Window, cx: &App) -> Option<PathBuf> {
    match window_folder(window, cx) {
        WindowFolder::Folder(root) => Some(root),
        WindowFolder::NoWiring | WindowFolder::NoFolder => None,
    }
}

/// What a save says when the tab's file went away under it.
pub fn gone_message(name: &str) -> String {
    format!(
        "{name} is no longer on disk — this tab keeps your draft, but there is no file to save to"
    )
}

/// Record where `item` was just written or read, for display — unless no window has
/// `root` open any more: a save or a disk change that lands after its folder closed must
/// not bring back an entry [`forget_closed_roots`] already dropped.
pub(super) fn record_placement(root: &Path, item: Item, cx: &mut App) {
    let mut files = registry(cx);
    if !files.iter().any(|file| file.root == root) && !is_open_root(root, cx) {
        return;
    }
    match files
        .iter_mut()
        .find(|file| file.root == root && file.item.id() == item.id())
    {
        Some(file) => file.item = item,
        None => files.push(RequestFile {
            root: root.to_path_buf(),
            item,
        }),
    }
    cx.set_global(RequestFiles(files));
}

/// The registry's entries, cloned for a change.
fn registry(cx: &App) -> Vec<RequestFile> {
    cx.try_global::<RequestFiles>()
        .map(|files| files.0.clone())
        .unwrap_or_default()
}

/// The request files under `snapshot`'s root become the ones it read (display only: a
/// stale snapshot shows a stale location for a moment, and no save trusts it).
pub fn adopt_snapshot(snapshot: &WorkspaceSnapshot, cx: &mut App) {
    if snapshot.root.as_os_str().is_empty() {
        // The tree's "no workspace yet" snapshot names no folder.
        return;
    }
    let root = snapshot.root.as_path();
    let mut files = registry(cx);
    files.retain(|file| file.root != root);
    files.extend(
        snapshot
            .items
            .values()
            .filter(|item| matches!(item.body, ItemBody::Request(_)) && item.path.is_some())
            .map(|item| RequestFile {
                root: root.to_path_buf(),
                item: item.clone(),
            }),
    );
    cx.set_global(RequestFiles(files));
}

/// Drop every request file under a root no window has open any more (`open_roots`).
fn forget_closed_roots(open_roots: &[PathBuf], cx: &mut App) {
    let files = registry(cx)
        .into_iter()
        .filter(|file| open_roots.contains(&file.root))
        .collect::<Vec<_>>();
    cx.set_global(RequestFiles(files));
}

/// Whether some window has `root` open now.
fn is_open_root(root: &Path, cx: &App) -> bool {
    cx.try_global::<Wiring>().is_some_and(|wiring| {
        wiring
            .openers
            .iter()
            .filter_map(WeakEntity::upgrade)
            .any(|opener| opener.read(cx).root() == Some(root))
    })
}

/// Drop `id`'s entry under `root` — `disk_change` saw its file go.
pub(super) fn forget_placement(root: &Path, id: &ItemId, cx: &mut App) {
    let files = registry(cx)
        .into_iter()
        .filter(|file| !(file.root == root && file.item.id() == Some(*id)))
        .collect::<Vec<_>>();
    cx.set_global(RequestFiles(files));
}

/// The save in flight for each editor that has one (see the module docs). An entry exists
/// exactly while its save runs.
struct PendingWrites(HashMap<EntityId, PendingWrite>);

impl Global for PendingWrites {}

/// One editor's save cycle: a save running now, and whether a further `workspace::Save`
/// press asked for another one while it ran ("save again").
#[derive(Clone)]
struct PendingWrite {
    save_again: bool,
}

/// Run `change` against the pending-write table and store the result back.
fn with_pending_writes<R>(
    cx: &mut App,
    change: impl FnOnce(&mut HashMap<EntityId, PendingWrite>) -> R,
) -> R {
    let mut table = cx
        .try_global::<PendingWrites>()
        .map_or_else(HashMap::new, |writes| writes.0.clone());
    let result = change(&mut table);
    cx.set_global(PendingWrites(table));
    result
}

/// `owner`'s save has started: a press from here on means "save again".
pub(crate) fn write_started(owner: EntityId, cx: &mut App) {
    with_pending_writes(cx, |writes| {
        writes.insert(owner, PendingWrite { save_again: false });
    });
}

/// A `workspace::Save` press while `owner`'s save runs: marks "save again" and reports
/// that a save is already in flight — so the press starts no second one.
pub(crate) fn mark_save_again(owner: EntityId, cx: &mut App) -> bool {
    with_pending_writes(cx, |writes| match writes.get_mut(&owner) {
        Some(pending) => {
            pending.save_again = true;
            true
        }
        None => false,
    })
}

/// `owner`'s save has finished; reports whether another save was asked for while it ran.
pub(crate) fn write_finished(owner: EntityId, cx: &mut App) -> bool {
    with_pending_writes(cx, |writes| {
        writes
            .remove(&owner)
            .is_some_and(|pending| pending.save_again)
    })
}

/// The app-wide wiring: the init guard and the snapshot observation behind it.
#[derive(Default)]
struct Wiring {
    started: bool,
    /// Every window's open-workspace state, to know which roots are still open.
    openers: Vec<WeakEntity<WorkspaceOpen>>,
    /// Kept so every window's snapshot keeps reaching [`adopt_snapshot`] (AGENTS.md).
    _subscriptions: Vec<Subscription>,
}

impl Global for Wiring {}

/// Register the `workspace::Save` handler (see the module docs), and keep the display
/// registry in step with every window's open workspace.
pub fn init(cx: &mut App) {
    if cx.default_global::<Wiring>().started {
        return;
    }
    cx.default_global::<Wiring>().started = true;
    cx.on_action(save_active_request);
    let subscription = cx.observe_new::<WorkspaceOpen>(|_opener, _window, cx| {
        let subscription = cx.subscribe_self(|opener, event, cx| {
            if matches!(event, WorkspaceOpenEvent::Opened { .. }) {
                // This opener is mid-update: its root comes from `opener`, every other
                // window's from its own state.
                let this = cx.entity_id();
                let mut open_roots: Vec<PathBuf> =
                    opener.root().map(Path::to_path_buf).into_iter().collect();
                let others = cx.global::<Wiring>().openers.clone();
                open_roots.extend(
                    others
                        .iter()
                        .filter_map(WeakEntity::upgrade)
                        .filter(|other| other.entity_id() != this)
                        .filter_map(|other| other.read(cx).root().map(Path::to_path_buf)),
                );
                forget_closed_roots(&open_roots, cx);
            }
            if let Some(snapshot) = opener.snapshot() {
                adopt_snapshot(snapshot, cx);
            }
        });
        // A window closing closes its folder too: entries no other window keeps open
        // go with it, not only at the next open.
        cx.on_release(|_opener, cx| {
            let open_roots: Vec<PathBuf> = cx
                .try_global::<Wiring>()
                .map(|wiring| wiring.openers.clone())
                .unwrap_or_default()
                .iter()
                .filter_map(WeakEntity::upgrade)
                .filter_map(|other| other.read(cx).root().map(Path::to_path_buf))
                .collect();
            forget_closed_roots(&open_roots, cx);
        })
        .detach();
        let weak = cx.weak_entity();
        let wiring = cx.default_global::<Wiring>();
        wiring.openers.retain(|opener| opener.upgrade().is_some());
        wiring.openers.push(weak);
        wiring._subscriptions.push(subscription);
    });
    cx.default_global::<Wiring>()
        ._subscriptions
        .push(subscription);
}

/// How a save ended, as its background half reports it.
pub enum SaveOutcome {
    /// Written: where the request lives now, the request as written in its body.
    Written(Box<RequestFile>),
    /// The workspace holds no item with the request's id.
    NotFound,
    /// The file the request was last seen in is there but cannot be read (a merge
    /// conflict, invalid JSON): nothing is written over it, and the tab is not gone.
    Unreadable(PathBuf),
    /// The save was refused or failed; the toast to show.
    Failed(String),
}

/// What a save — and `disk_change`'s banner — says about a request file that is there
/// but cannot be read.
pub fn unreadable_message(path: &Path) -> String {
    format!(
        "{} on disk could not be read — it may contain merge-conflict markers or invalid JSON. \
         Nothing is written over it",
        path.display()
    )
}

/// A save's background half: resolve the target on disk and write ([`resolve_and_write`]).
pub type SaveWork = Box<dyn FnOnce() -> SaveOutcome + Send>;

/// A save's foreground half, once its background half has run.
pub type SaveLanded = Box<dyn FnOnce(SaveOutcome, &mut App)>;

/// Runs a save on the write queue of the collections tree showing `root`
/// (`collections_panel` registers it; this crate cannot depend on that one). Hands the
/// save back when no tree shows `root`, and the caller runs it on its own task.
pub type SaveQueue =
    fn(&Path, AnyWindowHandle, SaveWork, SaveLanded, &mut App) -> Option<(SaveWork, SaveLanded)>;

struct SaveQueueRegistry(SaveQueue);

impl Global for SaveQueueRegistry {}

/// Make `queue` where saves run (the module docs' "one write queue").
pub fn register_save_queue(queue: SaveQueue, cx: &mut App) {
    cx.set_global(SaveQueueRegistry(queue));
}

/// Where a save writes.
enum SaveTarget {
    /// Read the workspace at this root and find the request by id.
    Resolve(PathBuf),
    /// A window without workspace wiring — only a test builds one (the app gives every
    /// window its `WorkspaceOpen`): the placement installed for it.
    #[cfg(test)]
    Installed(Box<RequestFile>),
}

/// The background half of every save: find where `request` lives now and write it there
/// (the module docs). `keep_disk_name`: the tab did not rename the request, so the name
/// the file holds now wins.
fn resolve_and_write(
    target: SaveTarget,
    mut request: Request,
    keep_disk_name: bool,
    last_seen: Option<PathBuf>,
) -> SaveOutcome {
    let name = request.name().to_string();
    let (root, mut item) = match target {
        #[cfg(test)]
        SaveTarget::Installed(file) => (file.root, file.item),
        SaveTarget::Resolve(root) => {
            let snapshot = match workspace_store::open(&root) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    return SaveOutcome::Failed(format!("Could not save {name} — {error}"));
                }
            };
            let Some(item) = request.id().and_then(|id| snapshot.items.get(&id).cloned()) else {
                // Not an item — but the file it was last seen in may be there, unreadable.
                return match last_seen.filter(|path| {
                    snapshot
                        .problems
                        .iter()
                        .any(|problem| problem.path == *path)
                }) {
                    Some(path) => SaveOutcome::Unreadable(root.join(path)),
                    None => SaveOutcome::NotFound,
                };
            };
            match &item.body {
                ItemBody::Request(on_disk)
                    if std::mem::discriminant(on_disk) == std::mem::discriminant(&request) =>
                {
                    if keep_disk_name {
                        request.set_name(on_disk.name());
                    }
                }
                ItemBody::Request(on_disk) => {
                    return SaveOutcome::Failed(format!(
                        "Could not save {name} — the workspace now holds it as a {} request",
                        on_disk.type_tag()
                    ));
                }
                _ => {
                    return SaveOutcome::Failed(format!(
                        "Could not save {name} — the workspace holds something else under its id"
                    ));
                }
            }
            (root, item)
        }
    };
    let target = target_name(&root, &item);
    item.body = ItemBody::Request(request);
    match workspace_store::save_item(&root, &item) {
        Ok(path) => {
            item.path = Some(path);
            SaveOutcome::Written(Box::new(RequestFile { root, item }))
        }
        Err(error) => SaveOutcome::Failed(format!("Could not save {target} — {error}")),
    }
}

/// What the "Save to…" picker gets from a tab with no file: the request to write, and
/// the two moments the tab must hear about.
pub struct UntitledSave {
    /// The tab's draft as it was when Save was pressed — what is written.
    pub request: Request,
    /// The user picked a target and the write is queued: from here on a further Save
    /// press is a "save again", never a second picker (and never a second file).
    pub queued: Box<dyn FnOnce(&mut App)>,
    /// The write landed: where the request now lives, or `None` when it did not land
    /// (the picker's write queue reports why). Runs exactly once after `queued`.
    pub landed: Landed,
}

/// Told where a queued write's new item landed on disk, or `None` when it did not land.
pub type Landed = Box<dyn FnOnce(Option<RequestFile>, &mut App)>;

/// Opens the "Save to…" picker for an [`UntitledSave`] in `window` (`collections_panel`
/// owns the picker and the tree's write queue it writes through).
pub type UntitledSaver = fn(UntitledSave, &mut Window, &mut App);

struct UntitledSaverRegistry(UntitledSaver);

impl Global for UntitledSaverRegistry {}

/// Make `saver` the picker a Save on a tab with no file opens.
pub fn register_untitled_saver(saver: UntitledSaver, cx: &mut App) {
    cx.set_global(UntitledSaverRegistry(saver));
}

/// The toast a Save shows when the window has no workspace to save into.
pub fn no_workspace_message(name: &str) -> String {
    format!("Open or create a workspace to save {name}")
}

/// The toast a Save shows when the tab has no file and no picker can offer one — its
/// file went away (`disk_change` flags it), or the window has no workspace wiring.
pub(crate) fn no_file_message(name: &str) -> String {
    format!("Could not save {name} — it has no file in a workspace yet")
}

/// A request tab that saves to a file: both editors implement it, so the save is one
/// path (DRY).
pub(crate) trait SavesToFile: Sized + 'static {
    /// The request as the tab holds it now — what a save writes.
    fn draft_request(&self) -> Request;
    /// The tab's name, for the messages.
    fn draft_name(&self) -> String;
    /// Whether the tab renamed its request since the last save.
    fn name_changed(&self) -> bool;
    /// The folder the tab's window had open at its last Save press.
    fn save_root(&self) -> Option<PathBuf>;
    fn set_save_root(&mut self, root: Option<PathBuf>);
    /// The folder the request had a file in, as far as the tab knows.
    fn had_file_in(&self) -> Option<PathBuf>;
    /// Why the tab refuses to save right now (its file is flagged gone), as the toast.
    fn refusal(&self) -> Option<String>;
    /// The save found no file where the tab had one: flag the tab.
    fn mark_gone(&mut self, cx: &mut Context<Self>);
    /// `written` landed in the tab's file: it is the saved baseline now (with the name
    /// the file kept, when the tab did not rename it). A "save again" pressed while it
    /// was written is [`land_save`]'s to run, against the folder open by then.
    fn adopt_written(&mut self, written: Request, cx: &mut Context<Self>);
}

/// `workspace::Save` on `editor`'s tab (the module docs): one save at a time, the window's
/// folder read now, the save started.
///
/// A draft whose auth holds a typed-in secret asks first
/// ([`crate::literal_secret_confirm`]); Cancel writes nothing and keeps the draft.
pub(crate) fn save_tab<T: SavesToFile>(editor: &mut T, window: &mut Window, cx: &mut Context<T>) {
    if literal_secret_confirm::has_typed_in_secret(&editor.draft_request()) {
        let tab = cx.weak_entity();
        let save: literal_secret_confirm::SaveAnyway = Box::new(move |window, cx| {
            if tab
                .update(cx, |editor, cx| save_confirmed(editor, window, cx))
                .is_err()
            {
                // The tab closed while the dialog was up; there is nothing to save.
            }
        });
        literal_secret_confirm::ask(editor.draft_name(), save, window, cx);
        return;
    }
    save_confirmed(editor, window, cx);
}

/// [`save_tab`] once nothing is left to ask.
fn save_confirmed<T: SavesToFile>(editor: &mut T, window: &mut Window, cx: &mut Context<T>) {
    if mark_save_again(cx.entity_id(), cx) {
        return;
    }
    let window_handle = window.window_handle();
    match window_folder(window, cx) {
        WindowFolder::NoFolder => {
            show_toast(
                window_handle,
                no_workspace_message(&editor.draft_name()),
                Severity::Info,
                cx,
            );
            return;
        }
        WindowFolder::Folder(root) => editor.set_save_root(Some(root)),
        WindowFolder::NoWiring => editor.set_save_root(None),
    }
    start_save(editor, window_handle, cx);
}

/// Start one save of the draft as it is now, into the folder [`save_tab`] recorded.
pub(crate) fn start_save<T: SavesToFile>(
    editor: &mut T,
    window_handle: AnyWindowHandle,
    cx: &mut Context<T>,
) {
    let root = editor.save_root();
    if let Some(refusal) = editor.refusal()
        && root.is_some()
        && editor.had_file_in() == root
    {
        // Flagged gone in this very folder (`disk_change`'s banner says why); in another
        // folder the disk decides, below.
        show_toast(window_handle, refusal, Severity::Warning, cx);
        return;
    }
    let request = editor.draft_request();
    let target = match &root {
        Some(root) => SaveTarget::Resolve(root.clone()),
        None => match installed_target(&request, cx) {
            Some(target) => target,
            None => {
                show_toast(
                    window_handle,
                    no_file_message(&editor.draft_name()),
                    Severity::Warning,
                    cx,
                );
                return;
            }
        },
    };
    // The file the request was last seen in (display), so an unreadable one is named.
    let last_seen = request
        .id()
        .and_then(|id| file_in(&id, root.as_deref(), cx))
        .and_then(|file| file.item.path);
    let keep_disk_name = !editor.name_changed();
    let owner = cx.entity_id();
    let tab = cx.weak_entity();
    write_started(owner, cx);
    let work: SaveWork =
        Box::new(move || resolve_and_write(target, request, keep_disk_name, last_seen));
    let landed: SaveLanded =
        Box::new(move |outcome, cx| land_save(outcome, owner, tab, window_handle, cx));
    let queue = cx
        .try_global::<SaveQueueRegistry>()
        .map(|registry| registry.0);
    let unqueued = match (root, queue) {
        (Some(root), Some(queue)) => queue(&root, window_handle, work, landed, cx),
        _ => Some((work, landed)),
    };
    if let Some((work, landed)) = unqueued {
        cx.spawn(async move |_, cx| {
            let outcome = cx.background_spawn(async move { work() }).await;
            cx.update(|cx| landed(outcome, cx));
        })
        .detach();
    }
}

/// The placement installed for a window without workspace wiring, as a save target —
/// only a test builds such a window (see [`SaveTarget`]).
#[cfg(test)]
fn installed_target(request: &Request, cx: &App) -> Option<SaveTarget> {
    let file = request.id().and_then(|id| file_for(&id, cx))?;
    Some(SaveTarget::Installed(Box::new(file)))
}

/// The app gives every window its workspace wiring: there is no installed fallback.
#[cfg(not(test))]
fn installed_target(_request: &Request, _cx: &App) -> Option<SaveTarget> {
    None
}

/// A save's foreground half: bind the tab to what was written, or tell it why not.
fn land_save<T: SavesToFile>(
    outcome: SaveOutcome,
    owner: EntityId,
    tab: WeakEntity<T>,
    window_handle: AnyWindowHandle,
    cx: &mut App,
) {
    match outcome {
        SaveOutcome::Written(file) => {
            let ItemBody::Request(written) = file.item.body.clone() else {
                write_finished(owner, cx);
                return;
            };
            record_placement(&file.root, file.item, cx);
            let save_again = write_finished(owner, cx);
            if tab
                .update(cx, |editor, cx| editor.adopt_written(written.clone(), cx))
                .is_err()
            {
                // The tab closed while the save ran; its file holds the request all the
                // same.
                return;
            }
            if save_again {
                save_again_in_window(tab, written, window_handle, cx);
            }
        }
        SaveOutcome::Failed(message) => {
            write_finished(owner, cx);
            show_toast(window_handle, message, Severity::Error, cx);
        }
        SaveOutcome::Unreadable(path) => {
            write_finished(owner, cx);
            show_toast(
                window_handle,
                unreadable_message(&path),
                Severity::Warning,
                cx,
            );
        }
        SaveOutcome::NotFound => {
            write_finished(owner, cx);
            let gone = tab.update(cx, |editor, cx| {
                let had_file_here =
                    editor.had_file_in().is_some() && editor.had_file_in() == editor.save_root();
                if had_file_here {
                    editor.mark_gone(cx);
                }
                had_file_here.then(|| editor.draft_name())
            });
            match gone {
                Ok(Some(name)) => {
                    show_toast(window_handle, gone_message(&name), Severity::Warning, cx);
                }
                Ok(None) => offer_picker(tab, window_handle, cx),
                Err(_) => {
                    // The tab closed while the save ran; there is nothing to save.
                }
            }
        }
    }
}

/// The "save again" pressed while a save ran: save the tab once more if its draft moved
/// on from `written` — through the same path a press takes, so the folder is the one the
/// window has open *now*. A folder switched mid-write gets the draft resolved there (or
/// the "no workspace" message), never written back into the folder that was closed.
/// Deferred: the window cannot be updated while it is on the update stack.
fn save_again_in_window<T: SavesToFile>(
    tab: WeakEntity<T>,
    written: Request,
    window_handle: AnyWindowHandle,
    cx: &mut App,
) {
    cx.defer(move |cx| {
        let saved = window_handle.update(cx, |_root, window, cx| {
            tab.update(cx, |editor, cx| {
                if editor.draft_request() != written {
                    save_confirmed(editor, window, cx);
                }
            })
        });
        if !matches!(saved, Ok(Ok(()))) {
            // Handled: the window or the tab closed in between; there is nothing left
            // to save again.
        }
    });
}

/// The tab never had a file in its folder: the "Save to…" picker asks where.
fn offer_picker<T: SavesToFile>(tab: WeakEntity<T>, window_handle: AnyWindowHandle, cx: &mut App) {
    let opened = window_handle.update(cx, |_root, window, cx| {
        tab.update(cx, |editor, cx| {
            if !offer_save_to(editor, window, cx) {
                show_toast(
                    window_handle,
                    no_file_message(&editor.draft_name()),
                    Severity::Warning,
                    cx,
                );
            }
        })
    });
    if !matches!(opened, Ok(Ok(()))) {
        // The window or the tab went away while the save ran; there is nobody to ask.
    }
}

/// The "Save to…" picker for a tab with no file in its window's folder. `false` when there
/// is no picker to offer (no workspace wiring, or none registered).
pub(crate) fn offer_save_to<T: SavesToFile>(
    editor: &T,
    window: &mut Window,
    cx: &mut Context<T>,
) -> bool {
    let window_handle = window.window_handle();
    match window_folder(window, cx) {
        WindowFolder::NoWiring => return false,
        WindowFolder::NoFolder => {
            show_toast(
                window_handle,
                no_workspace_message(&editor.draft_name()),
                Severity::Info,
                cx,
            );
            return true;
        }
        WindowFolder::Folder(_) => {}
    }
    let Some(saver) = cx
        .try_global::<UntitledSaverRegistry>()
        .map(|registry| registry.0)
    else {
        return false;
    };
    let owner = cx.entity_id();
    let tab = cx.weak_entity();
    let request = editor.draft_request();
    let written = request.clone();
    let save = UntitledSave {
        request,
        queued: Box::new(move |cx| write_started(owner, cx)),
        landed: Box::new(move |placed, cx| {
            let save_again = write_finished(owner, cx);
            let Some(file) = placed else {
                return;
            };
            record_placement(&file.root, file.item, cx);
            if tab
                .update(cx, |editor, cx| editor.adopt_written(written.clone(), cx))
                .is_err()
            {
                // The tab closed while the write ran; its file holds the request all
                // the same.
                return;
            }
            if save_again {
                save_again_in_window(tab, written, window_handle, cx);
            }
        }),
    };
    saver(save, window, cx);
    true
}

/// `workspace::Save` (Ctrl-S / Cmd-S) for the request tab active in the active window —
/// and only while that editor has the keyboard. Any other kind of tab is not a request to
/// save and is left alone.
fn save_active_request(_: &Save, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    cx.defer(move |cx| {
        if window_handle
            .update(cx, |root, window, cx| {
                let Ok(workspace) = root.downcast::<Workspace>() else {
                    return;
                };
                let (editor, strip_focused) = workspace.read_with(cx, |workspace, cx| {
                    let pane = workspace.center_pane().read(cx);
                    (
                        pane.active_item().map(|item| item.to_any_view()),
                        pane.tab_strip_focused(window, cx),
                    )
                });
                let Some(view) = editor else {
                    return;
                };
                // The active tab is not enough: the keystroke reaches this handler even
                // while a dock panel, a modal or a picker has the keyboard, and only the
                // request the user is working in — its editor, or the tab strip showing
                // it — may write its file behind them.
                if let Ok(editor) = view.clone().downcast::<RequestEditor>() {
                    if strip_focused
                        || editor
                            .read(cx)
                            .focus_handle(cx)
                            .contains_focused(window, cx)
                    {
                        editor.update(cx, |editor, cx| editor.save(window, cx));
                    }
                } else if let Ok(editor) = view.downcast::<GraphQlEditor>()
                    && (strip_focused
                        || editor
                            .read(cx)
                            .focus_handle(cx)
                            .contains_focused(window, cx))
                {
                    editor.update(cx, |editor, cx| editor.save(window, cx));
                }
            })
            .is_err()
        {
            // The window closed between the keystroke and this callback; there is no
            // request left to save.
        }
    });
}

impl RequestEditor {
    /// Save this tab's draft (the module docs): to the file the workspace holds it in
    /// now, or — with none there — through the "Save to…" picker.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        save_tab(self, window, cx);
    }
}

impl SavesToFile for RequestEditor {
    fn draft_request(&self) -> Request {
        Request::Http(self.draft.clone())
    }

    fn draft_name(&self) -> String {
        self.draft.name.clone()
    }

    fn name_changed(&self) -> bool {
        self.draft.name != self.saved.name
    }

    fn save_root(&self) -> Option<PathBuf> {
        self.save_root.clone()
    }

    fn set_save_root(&mut self, root: Option<PathBuf>) {
        self.save_root = root;
    }

    fn had_file_in(&self) -> Option<PathBuf> {
        self.had_file_in.clone()
    }

    /// A tab `disk_change` flagged gone keeps its "no file in a workspace yet" refusal:
    /// its banner already says why.
    fn refusal(&self) -> Option<String> {
        self.file_gone
            .as_ref()
            .map(|_| no_file_message(&self.draft.name))
    }

    fn mark_gone(&mut self, cx: &mut Context<Self>) {
        self.file_gone = Some(SharedString::from(gone_message(&self.draft.name)));
        cx.notify();
    }

    fn adopt_written(&mut self, written: Request, cx: &mut Context<Self>) {
        let Request::Http(written) = written else {
            return;
        };
        if self.draft.name == self.saved.name && self.draft.name != written.name {
            // The tab kept its name; the file's (renamed elsewhere) is the name now.
            self.draft.name = written.name.clone();
        }
        // Exactly the draft that landed: an edit typed while the write ran leaves the
        // tab dirty against this one.
        self.saved = written;
        if self.save_root.is_some() {
            self.had_file_in = self.save_root.clone();
        }
        self.file_gone = None;
        cx.notify();
    }
}

/// What a save's messages name: the file the write targets, or the request's name for one
/// that has never been written and so has no file name yet.
pub(crate) fn target_name(root: &Path, item: &Item) -> String {
    item.path
        .as_deref()
        .map_or_else(|| item.name(), |path| root.join(path).display().to_string())
}

/// Show `message` as a toast over the workspace shell hosting `window_handle`. The update
/// is deferred: a window cannot be updated while it is on the update stack. A message that
/// cannot be shown — the window closed, or its root is not a [`Workspace`] — is logged
/// instead (AGENTS.md › errors reach the user). The message names the file and the reason
/// only: never a request body, headers or secrets.
pub(super) fn show_toast(
    window_handle: AnyWindowHandle,
    message: impl Into<SharedString>,
    level: Severity,
    cx: &mut App,
) {
    let message = message.into();
    cx.defer(move |cx| {
        let shown = window_handle.update(cx, |root, _window, cx| {
            let Ok(workspace) = root.downcast::<Workspace>() else {
                return false;
            };
            workspace.update(cx, |workspace, cx| {
                workspace.show_toast(message.clone(), level, None, cx);
            });
            true
        });
        if !matches!(shown, Ok(true)) {
            log::error!("{message}");
        }
    });
}

#[cfg(test)]
#[path = "save_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "save_literal_secret_tests.rs"]
mod literal_secret_tests;

#[cfg(test)]
#[path = "save_tab_strip_tests.rs"]
mod tab_strip_tests;

#[cfg(test)]
#[path = "save_again_folder_tests.rs"]
mod again_folder_tests;
