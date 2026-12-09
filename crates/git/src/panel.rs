//! The Git panel (REQ-COLLAB-04): a left-dock panel listing the workspace's changed files
//! by request name, with a branch switcher, a checkbox per change, a commit message and
//! Commit / Fetch / Pull / Push. Layout, spacing and copy follow the Figma board
//! "SPEC · Git panel · states" (88:1127), which supersedes "GAP · Git panel" (25:4358)
//! and keeps its measurements.
//!
//! The entry list with staging checkboxes, the commit area and the one-command-in-flight
//! flow are adapted from Zed's `crates/git_ui/src/git_panel.rs` (rev
//! 0cc1ffb6b324165ec173a016c5548520c1eeb7ec, GPL-3.0-or-later, Copyright Zed Industries),
//! stripped of its editor, project, tree view, AI and remote-host machinery: the commit
//! box is our `text_input::TextArea` and every git call goes through this crate's own
//! CLI wrapper on a background task (AGENTS.md › async).
//!
//! The panel refreshes when its window's workspace watcher reports a change (the
//! [`WorkspaceOpen`] events), when the window regains focus, and after each command.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;

use api_model::SecretValues;
use gpui::{
    App, Context, ElementId, Entity, EntityId, FocusHandle, Focusable, Global, KeyDownEvent, Role,
    Subscription, Task, WeakEntity, Window, anchored, deferred,
};
use pustman_actions::git::{
    Commit, Fetch, Pull, Push, ShowItemDiff, StageSelected, TogglePanel, UnstageSelected,
};
use text_input::TextArea;
use ui::prelude::*;
use workspace::{DockPosition, Panel, Workspace, WorkspaceOpen};

use crate::branch_picker::{BranchChoice, BranchPicker, BranchPickerEvent};
use crate::changes::{Change, ChangeKind};
use crate::commands::Branch;
use crate::diff_view::ItemDiffView;
use crate::item_diff::{DiffBase, ItemDiff};
use crate::status::GitError;

/// The panel's stable id in the dock.
pub(crate) const PANEL_ID: &str = "git";

/// The key context the change list answers Up, Down and Space in.
const LIST_KEY_CONTEXT: &str = "GitPanelList";

/// Board 25:4358's measurements, panel-relative.
const ROW_HEIGHT_PX: f32 = 28.;
/// A change row's pitch: a 28 px row and the board's 8 px between rows.
const ROW_PITCH_PX: f32 = 36.;
/// The status letter's column.
const STATUS_COLUMN_PX: f32 = 14.;
/// The "CHANGES (N)" section label's line.
const SECTION_LABEL_HEIGHT_PX: f32 = 14.;
/// The branch switcher's box, select-shaped.
const SWITCHER_HEIGHT_PX: f32 = 28.;
/// The branch row's width in the 248 px panel: the board's 231 px.
const BRANCH_ROW_WIDTH_PX: f32 = 231.;
/// The commit message box.
const MESSAGE_HEIGHT_PX: f32 = 72.;

/// Test hooks (`VisualTestContext::debug_bounds`).
pub(crate) const EMPTY_STATE_ID: &str = "git-panel-empty-state";
pub(crate) const LIST_SELECTOR: &str = "git-panel-list";
pub(crate) const COMMIT_BUTTON_ID: &str = "git-panel-commit";
pub(crate) const PUSH_BUTTON_ID: &str = "git-panel-push";
pub(crate) const FETCH_BUTTON_ID: &str = "git-panel-fetch";
pub(crate) const PULL_BUTTON_ID: &str = "git-panel-pull";
pub(crate) const BRANCH_SWITCHER_ID: &str = "git-panel-branch";
pub(crate) const TRY_AGAIN_ID: &str = "git-panel-try-again";
pub(crate) const CLEAN_STATE_ID: &str = "git-panel-clean";
pub(crate) const LOADING_ID: &str = "git-panel-loading";
pub(crate) const ERROR_REASON_ID: &str = "git-panel-error-reason";
pub(crate) const INIT_BUTTON_ID: &str = "git-panel-init";

/// The row's debug selector: its file path, the stable key of the change.
pub(crate) fn row_selector(path: &Path) -> String {
    format!("git-panel-row-{}", path.display())
}

/// A git answer on its way to the panel. Boxed so the app answers with a real `git`
/// child and the tests with fixed values: a `smol::process` future is woken by the
/// async-io reactor's thread, which GPUI's test scheduler refuses (the Decision
/// `status_item`'s seam exists for).
pub(crate) type Answer<T> = Pin<Box<dyn Future<Output = Result<T, GitError>> + Send>>;

/// What the panel shows of one repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepositoryState {
    pub branch: String,
    pub changes: Vec<Change>,
}

/// Where the panel gets git's answers from and sends its commands to.
pub(crate) trait GitBackend: Send + Sync {
    /// The branch and changes of the repository containing `root`; `Ok(None)` outside one.
    fn read(&self, root: PathBuf) -> Answer<Option<RepositoryState>>;
    /// Stage `stage`, unstage `unstage`, then commit the index with `message`.
    fn commit(
        &self,
        root: PathBuf,
        stage: Vec<PathBuf>,
        unstage: Vec<PathBuf>,
        message: String,
    ) -> Answer<()>;
    fn fetch(&self, root: PathBuf) -> Answer<()>;
    fn pull(&self, root: PathBuf) -> Answer<()>;
    fn push(&self, root: PathBuf) -> Answer<()>;
    fn branches(&self, root: PathBuf) -> Answer<Vec<Branch>>;
    fn switch_branch(&self, root: PathBuf, name: String) -> Answer<()>;
    /// The remote-tracking branches (`origin/main`). Defaults to none for backends
    /// without remotes.
    fn remote_branches(&self, _root: PathBuf) -> Answer<Vec<String>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    /// Create `name` from HEAD and check it out. Defaults to a refusal.
    fn create_branch(&self, _root: PathBuf, _name: String) -> Answer<()> {
        Box::pin(std::future::ready(Err(GitError::Run {
            reason: "this backend cannot create a branch".to_owned(),
        })))
    }
    /// Create a local branch tracking the remote branch `remote` and check it out.
    /// Defaults to a refusal.
    fn track_branch(&self, _root: PathBuf, _remote: String) -> Answer<()> {
        Box::pin(std::future::ready(Err(GitError::Run {
            reason: "this backend cannot track a remote branch".to_owned(),
        })))
    }
    /// How far HEAD is ahead of its upstream; `Ok(None)` when the branch has none.
    /// Defaults to "no upstream" for backends that do not track one.
    fn ahead(&self, _root: PathBuf) -> Answer<Option<Ahead>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    /// The field-level diff of `path` between HEAD and the working tree; `Ok(None)` when
    /// there is none to show. Defaults to none for backends without diffs.
    fn item_diff(&self, _root: PathBuf, _path: PathBuf) -> Answer<Option<ItemDiff>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    /// `git init` in `root`. Defaults to a refusal for backends that cannot create one.
    fn init(&self, _root: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Err(GitError::Run {
            reason: "this backend cannot initialize a repository".to_owned(),
        })))
    }
}

/// The current branch's lead over its upstream: what the clean state offers to push.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ahead {
    /// The upstream's short name, `origin/main`.
    pub upstream: String,
    pub commits: usize,
}

/// `git <arguments>`'s stdout, or `None` when git exits non-zero (no upstream).
async fn read_output(root: &Path, arguments: &[&str]) -> Result<Option<String>, GitError> {
    let output = crate::status::git_command(root, std::env::vars_os())
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| GitError::Run {
            reason: error.to_string(),
        })?;
    if !output.status.success() {
        return Ok(None);
    }
    String::from_utf8(output.stdout)
        .map(Some)
        .map_err(|error| GitError::Unreadable {
            reason: error.to_string(),
        })
}

/// The app's backend: the user's own `git` CLI. The crate's futures are not `Send`
/// (they hold the environment across an await), so each is driven to completion on the
/// background executor's thread; the child's IO is the async-io reactor's work.
pub(crate) struct GitCli;

impl GitBackend for GitCli {
    fn read(&self, root: PathBuf) -> Answer<Option<RepositoryState>> {
        Box::pin(async move {
            smol::block_on(async {
                let Some(status) = crate::status(&root).await? else {
                    return Ok(None);
                };
                let changes = crate::changes(&root).await?.unwrap_or_default();
                Ok(Some(RepositoryState {
                    branch: status.branch,
                    changes,
                }))
            })
        })
    }

    fn commit(
        &self,
        root: PathBuf,
        stage: Vec<PathBuf>,
        unstage: Vec<PathBuf>,
        message: String,
    ) -> Answer<()> {
        Box::pin(async move {
            smol::block_on(async {
                if !unstage.is_empty() {
                    crate::unstage(&root, &unstage).await?;
                }
                if !stage.is_empty() {
                    crate::stage(&root, &stage).await?;
                }
                crate::commit(&root, &message).await
            })
        })
    }

    fn init(&self, root: PathBuf) -> Answer<()> {
        Box::pin(async move { smol::block_on(crate::init_repository(&root)) })
    }

    fn fetch(&self, root: PathBuf) -> Answer<()> {
        Box::pin(async move { smol::block_on(crate::fetch(&root)) })
    }

    fn pull(&self, root: PathBuf) -> Answer<()> {
        Box::pin(async move { smol::block_on(crate::pull(&root)) })
    }

    fn push(&self, root: PathBuf) -> Answer<()> {
        Box::pin(async move { smol::block_on(crate::push(&root)) })
    }

    fn branches(&self, root: PathBuf) -> Answer<Vec<Branch>> {
        Box::pin(async move { smol::block_on(crate::branches(&root)) })
    }

    fn switch_branch(&self, root: PathBuf, name: String) -> Answer<()> {
        Box::pin(async move { smol::block_on(crate::switch_branch(&root, &name)) })
    }

    fn remote_branches(&self, root: PathBuf) -> Answer<Vec<String>> {
        Box::pin(async move { smol::block_on(crate::remote_branches(&root)) })
    }

    fn create_branch(&self, root: PathBuf, name: String) -> Answer<()> {
        Box::pin(async move { smol::block_on(crate::create_branch(&root, &name)) })
    }

    fn track_branch(&self, root: PathBuf, remote: String) -> Answer<()> {
        Box::pin(async move { smol::block_on(crate::track_branch(&root, &remote)) })
    }

    fn item_diff(&self, root: PathBuf, path: PathBuf) -> Answer<Option<ItemDiff>> {
        // Secret values live in the keychain, never in workspace files; credential
        // headers are masked by `item_diff` whatever they hold, raw fallback included.
        Box::pin(async move {
            smol::block_on(crate::item_diff(
                &root,
                &path,
                DiffBase::Head,
                &SecretValues::default(),
            ))
        })
    }

    fn ahead(&self, root: PathBuf) -> Answer<Option<Ahead>> {
        Box::pin(async move {
            smol::block_on(async {
                let Some(upstream) = read_output(
                    &root,
                    &[
                        "rev-parse",
                        "--abbrev-ref",
                        "--symbolic-full-name",
                        "@{upstream}",
                    ],
                )
                .await?
                else {
                    return Ok(None);
                };
                let Some(count) =
                    read_output(&root, &["rev-list", "--count", "@{upstream}..HEAD"]).await?
                else {
                    return Ok(None);
                };
                let commits =
                    count
                        .trim()
                        .parse::<usize>()
                        .map_err(|error| GitError::Unreadable {
                            reason: error.to_string(),
                        })?;
                Ok(Some(Ahead {
                    upstream: upstream.trim().to_owned(),
                    commits,
                }))
            })
        })
    }
}

/// What the body shows when it is not the change list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Listing {
    /// No workspace folder is open in this window.
    NoWorkspace,
    /// The first read is in flight.
    Loading,
    /// The workspace is not inside a repository.
    NotARepository,
    /// git failed on the repository: the first line of its error.
    Failed(SharedString),
    /// The repository was read: the rows (or the clean state when there are none).
    Ready,
}

/// One change and whether it goes into the next commit.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub change: Change,
    pub checked: bool,
}

impl Row {
    /// The row's label: the request name, or the file name for any other file.
    pub(crate) fn label(&self) -> String {
        match &self.change.name {
            Some(name) => name.clone(),
            None => self
                .change
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.change.path.display().to_string()),
        }
    }

    /// The muted path beside the label: the file's folder, `collections/orders/`; empty
    /// for a file at the workspace root.
    pub(crate) fn folder(&self) -> String {
        match self.change.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => format!("{}/", parent.display()),
            _ => String::new(),
        }
    }
}

/// The Commit button's label: how many checked files go into the commit.
pub(crate) fn commit_label(checked: usize) -> String {
    if checked == 1 {
        "Commit 1 file".to_owned()
    } else {
        format!("Commit {checked} files")
    }
}

/// "N commit(s)".
fn commits_phrase(commits: usize) -> String {
    if commits == 1 {
        "1 commit".to_owned()
    } else {
        format!("{commits} commits")
    }
}

/// The clean state's line: the tree is clean, and how far it leads its upstream.
pub(crate) fn clean_message(ahead: Option<&Ahead>) -> String {
    match ahead {
        Some(ahead) if ahead.commits > 0 => format!(
            "Working tree clean. {} ahead of {}.",
            commits_phrase(ahead.commits),
            ahead.upstream
        ),
        _ => "Working tree clean.".to_owned(),
    }
}

/// The line of a git error the error state shows: git's own first line, without the
/// wrapper's "git could not be run" framing.
pub(crate) fn error_reason(error: &GitError) -> String {
    let message = match error {
        GitError::Run { reason } | GitError::Unreadable { reason } => reason.clone(),
        GitError::NeedsMerge { .. } => error.to_string(),
    };
    message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// The git command in flight: what is disabled and which button shows it running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Commit,
    Fetch,
    Pull,
    Push,
    SwitchBranch,
    Init,
}

impl Command {
    fn verb(self) -> &'static str {
        match self {
            Self::Commit => "Commit",
            Self::Fetch => "Fetch",
            Self::Pull => "Pull",
            Self::Push => "Push",
            Self::SwitchBranch => "Switch branch",
            Self::Init => "git init",
        }
    }

    fn done(self) -> Option<&'static str> {
        match self {
            Self::Fetch => Some("Fetched from the remote"),
            Self::Pull => Some("Pulled from the remote"),
            Self::Push => Some("Pushed to the remote"),
            Self::Init => Some("Initialized a Git repository"),
            Self::Commit | Self::SwitchBranch => None,
        }
    }
}

/// The toast a failed command shows: the command and git's own error line.
pub(crate) fn failure_message(command: Command, error: &GitError) -> String {
    let reason = match error {
        GitError::Run { reason } | GitError::Unreadable { reason } => reason.clone(),
        GitError::NeedsMerge { .. } => error.to_string(),
    };
    match command {
        // "Switching branch failed" reads as a status, not an outcome; say what did
        // not happen.
        Command::SwitchBranch => format!("Couldn't switch branches: {reason}"),
        command => format!("{} failed: {reason}", command.verb()),
    }
}

/// Marks the list's key bindings as installed.
struct ListKeysBound;

impl Global for ListKeysBound {}

/// The open branch menu and the subscription that closes it.
struct BranchMenu {
    menu: Entity<BranchPicker>,
    _subscription: Subscription,
}

/// The Git panel.
pub struct GitPanel {
    backend: Arc<dyn GitBackend>,
    workspace: WeakEntity<Workspace>,
    root: Option<PathBuf>,
    listing: Listing,
    branch: Option<String>,
    rows: Vec<Row>,
    selected: Option<usize>,
    message: Entity<TextArea>,
    list_focus: FocusHandle,
    /// The panel root's handle: always drawn, so the header and commit-area buttons
    /// dispatch through it in every state, rows or none.
    panel_focus: FocusHandle,
    /// Whether the commit message is empty or whitespace, kept on every message change.
    message_blank: bool,
    /// The rows' paths, the list's stable element ids: rebuilt when a read lands, never
    /// per frame.
    row_paths: Arc<Vec<PathBuf>>,
    /// HEAD's lead over its upstream, read with the status.
    ahead: Option<Ahead>,
    branch_menu: Option<BranchMenu>,
    /// The read in flight; replacing it cancels the older answer (AGENTS.md › Task).
    refreshing: Option<Task<()>>,
    /// The branch list being read for the menu; its own field so a refresh never
    /// cancels it.
    branch_menu_task: Option<Task<()>>,
    /// The diff being read for a row; a newer request replaces (cancels) it.
    diff_task: Option<Task<()>>,
    /// The one command in flight; its buttons are disabled while it runs.
    running: Option<(Command, Task<()>)>,
    _subscriptions: Vec<Subscription>,
}

impl GitPanel {
    pub(crate) fn new(
        backend: Arc<dyn GitBackend>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The list's keys go in once per app (the `history_panel` shape), reusing the
        // ui component actions instead of declaring new ones.
        if cx.try_global::<ListKeysBound>().is_none() {
            cx.set_global(ListKeysBound);
            cx.bind_keys([
                gpui::KeyBinding::new("down", SelectNext, Some(LIST_KEY_CONTEXT)),
                gpui::KeyBinding::new("up", SelectPrevious, Some(LIST_KEY_CONTEXT)),
            ]);
        }
        let message = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_placeholder(SharedString::new_static("Commit message"))
                // The message box draws its own frame and focus border.
                .without_focus_ring()
        });
        let _message_observer = cx.observe(&message, |this, message, cx| {
            // Read once per change, never per frame.
            this.message_blank = message.read(cx).text().trim().is_empty();
            cx.notify();
        });
        let _activation_observer =
            cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                if window.is_window_active() {
                    this.refresh(cx);
                }
            });
        Self {
            backend,
            workspace,
            root: None,
            listing: Listing::NoWorkspace,
            branch: None,
            rows: Vec::new(),
            selected: None,
            message,
            list_focus: cx.focus_handle().tab_stop(true),
            panel_focus: cx.focus_handle(),
            message_blank: true,
            row_paths: Arc::new(Vec::new()),
            ahead: None,
            branch_menu: None,
            refreshing: None,
            branch_menu_task: None,
            diff_task: None,
            running: None,
            _subscriptions: vec![_message_observer, _activation_observer],
        }
    }

    /// Follow `open`'s workspace folder: every event it emits — a folder opened, the
    /// watcher's snapshot landed (REQ-COLLAB-01) — re-reads the root and refreshes.
    pub(crate) fn watch_open(&mut self, open: &Entity<WorkspaceOpen>, cx: &mut Context<Self>) {
        self._subscriptions
            .push(cx.subscribe(open, |this, open, _event, cx| {
                let root = open.read_with(cx, |open, _cx| open.root().map(Path::to_path_buf));
                this.set_root(root, cx);
            }));
        let root = open.read_with(cx, |open, _cx| open.root().map(Path::to_path_buf));
        self.set_root(root, cx);
    }

    /// Point the panel at `root` and read it.
    pub(crate) fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        if root != self.root {
            // Another folder: nothing read for the old one applies.
            self.rows.clear();
            self.row_paths = Arc::new(Vec::new());
            self.branch = None;
            self.ahead = None;
            self.selected = None;
            self.listing = Listing::Loading;
        }
        self.root = root;
        self.refresh(cx);
    }

    /// Re-read the repository on a background task.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            self.listing = Listing::NoWorkspace;
            self.rows.clear();
            self.row_paths = Arc::new(Vec::new());
            self.branch = None;
            self.ahead = None;
            self.refreshing = None;
            cx.notify();
            return;
        };
        let backend = Arc::clone(&self.backend);
        self.refreshing = Some(cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(backend.read(root.clone()))
                .await;
            // The lead over the upstream only feeds the clean state's line and Push
            // label: a failure to read it shows no lead rather than an error state.
            let ahead = match answer {
                Ok(Some(_)) => cx
                    .background_executor()
                    .spawn(backend.ahead(root))
                    .await
                    .ok()
                    .flatten(),
                _ => None,
            };
            // The window closed while git was answering: nobody is left to show it to.
            this.update(cx, |panel, cx| {
                panel.ahead = ahead;
                panel.apply(answer, cx);
            })
            .ok();
        }));
    }

    fn apply(&mut self, answer: Result<Option<RepositoryState>, GitError>, cx: &mut Context<Self>) {
        self.refreshing = None;
        match answer {
            Ok(Some(state)) => {
                // A row the user unticked stays unticked across a refresh.
                let unchecked: Vec<PathBuf> = self
                    .rows
                    .iter()
                    .filter(|row| !row.checked)
                    .map(|row| row.change.path.clone())
                    .collect();
                self.rows = state
                    .changes
                    .into_iter()
                    .map(|change| Row {
                        checked: !unchecked.contains(&change.path),
                        change,
                    })
                    .collect();
                self.branch = Some(state.branch);
                self.selected = match self.selected {
                    _ if self.rows.is_empty() => None,
                    Some(index) => Some(index.min(self.rows.len().saturating_sub(1))),
                    None => None,
                };
                self.listing = Listing::Ready;
            }
            Ok(None) => {
                self.rows.clear();
                self.branch = None;
                self.selected = None;
                self.listing = Listing::NotARepository;
            }
            Err(error) => {
                self.rows.clear();
                self.selected = None;
                // The branch row stays: the branch last read is still checked out.
                self.listing = Listing::Failed(SharedString::from(error_reason(&error)));
            }
        }
        self.row_paths = Arc::new(
            self.rows
                .iter()
                .map(|row| row.change.path.clone())
                .collect(),
        );
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn listing(&self) -> &Listing {
        &self.listing
    }

    #[cfg(test)]
    pub(crate) fn has_branch_menu(&self) -> bool {
        self.branch_menu.is_some()
    }

    #[cfg(test)]
    pub(crate) fn branch_picker(&self) -> Option<Entity<BranchPicker>> {
        self.branch_menu.as_ref().map(|menu| menu.menu.clone())
    }

    #[cfg(test)]
    pub(crate) fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn is_running_command(&self) -> bool {
        self.is_running()
    }

    #[cfg(test)]
    pub(crate) fn can_commit_now(&self, cx: &App) -> bool {
        self.can_commit(cx)
    }

    #[cfg(test)]
    pub(crate) fn rows(&self) -> &[Row] {
        &self.rows
    }

    #[cfg(test)]
    pub(crate) fn message(&self) -> &Entity<TextArea> {
        &self.message
    }

    #[cfg(test)]
    pub(crate) fn list_focus_handle(&self) -> &FocusHandle {
        &self.list_focus
    }

    fn checked_count(&self) -> usize {
        self.rows.iter().filter(|row| row.checked).count()
    }

    pub(crate) fn set_checked(&mut self, index: usize, checked: bool, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get_mut(index) {
            row.checked = checked;
            cx.notify();
        }
    }

    fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        // With nothing selected the focus ring sits on the first row: Space acts there.
        if self.selected.is_none() && !self.rows.is_empty() {
            self.selected = Some(0);
        }
        let Some(index) = self.selected else {
            return;
        };
        let checked = self.rows.get(index).is_some_and(|row| row.checked);
        self.set_checked(index, !checked, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _window: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(true, cx);
    }

    fn select_previous(
        &mut self,
        _: &SelectPrevious,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selection(false, cx);
    }

    fn move_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        self.selected = Some(match (self.selected, forward) {
            (None, true) => 0,
            (None, false) => last,
            (Some(index), true) => (index + 1).min(last),
            (Some(index), false) => index.saturating_sub(1),
        });
        cx.notify();
    }

    fn on_list_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Space toggles the selected row's checkbox, as on any focused checkbox — only
        // while the list itself holds focus: a focused row checkbox answers Space itself,
        // and handling it here too would flip a second row.
        if event.keystroke.key == "space"
            && !event.keystroke.modifiers.modified()
            && self.list_focus.is_focused(window)
        {
            self.toggle_selected(cx);
            cx.stop_propagation();
        } else if event.keystroke.key == "enter"
            && !event.keystroke.modifiers.modified()
            && self.list_focus.is_focused(window)
        {
            self.open_diff(window, cx);
            cx.stop_propagation();
        }
    }

    fn show_item_diff(&mut self, _: &ShowItemDiff, window: &mut Window, cx: &mut Context<Self>) {
        self.open_diff(window, cx);
    }

    /// Open the selected row's diff as a read-only tab (board 95:1275); an already open
    /// diff of the same file is re-read in a fresh tab in its place.
    pub(crate) fn open_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.listing != Listing::Ready {
            return;
        }
        let index = self.selected.unwrap_or(0);
        let (Some(row), Some(root)) = (self.rows.get(index), self.root.clone()) else {
            return;
        };
        self.selected = Some(index);
        let name = row.label();
        let path = row.change.path.clone();
        let answer = self.backend.item_diff(root, path.clone());
        let return_focus = self.list_focus.clone();
        self.diff_task = Some(cx.spawn_in(window, async move |this, cx| {
            let diff = cx.background_executor().spawn(answer).await;
            this.update_in(cx, |panel, window, cx| {
                panel.diff_task = None;
                match diff {
                    Ok(Some(diff)) => panel.show_diff(name, diff, return_focus, window, cx),
                    Ok(None) => {
                        panel.toast(format!("No diff to show for {name}"), Severity::Info, cx)
                    }
                    Err(error) => panel.toast(
                        format!("Diff of {name} failed: {}", error_reason(&error)),
                        Severity::Error,
                        cx,
                    ),
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn show_diff(
        &mut self,
        name: String,
        diff: ItemDiff,
        return_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let pane = workspace.read(cx).center_pane().clone();
        let path = diff.path.clone();
        let view = cx.new(|cx| ItemDiffView::new(name, diff, Some(return_focus), cx));
        view.update(cx, |view, _cx| view.set_pane(pane.downgrade()));
        pane.update(cx, |pane, cx| {
            let stale: Vec<EntityId> = pane
                .items()
                .filter_map(|item| item.to_any_view().downcast::<ItemDiffView>().ok())
                .filter(|open| open.read(cx).path() == path)
                .map(|open| open.entity_id())
                .collect();
            for entity_id in stale {
                pane.close_tab(entity_id, cx);
            }
            pane.add_tab_item(view.clone(), cx);
        });
        window.focus(&view.focus_handle(cx), cx);
    }

    fn stage_selected(&mut self, _: &StageSelected, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.selected {
            self.set_checked(index, true, cx);
        }
    }

    fn unstage_selected(
        &mut self,
        _: &UnstageSelected,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.selected {
            self.set_checked(index, false, cx);
        }
    }

    fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn can_commit(&self, _cx: &App) -> bool {
        !self.is_running() && self.checked_count() > 0 && !self.message_blank
    }

    fn commit(&mut self, _: &Commit, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        let message = self.message.read(cx).text();
        let mut stage = Vec::new();
        let mut unstage = Vec::new();
        for row in &self.rows {
            if row.checked {
                stage.push(row.change.path.clone());
                // A rename's old path is half of the change: staged with it.
                stage.extend(row.change.original_path.clone());
            } else if row.change.is_staged() {
                unstage.push(row.change.path.clone());
            }
        }
        self.run(Command::Commit, window, cx, move |backend, root| {
            backend.commit(root, stage, unstage, message)
        });
    }

    fn fetch(&mut self, _: &Fetch, window: &mut Window, cx: &mut Context<Self>) {
        self.run(Command::Fetch, window, cx, |backend, root| {
            backend.fetch(root)
        });
    }

    fn pull(&mut self, _: &Pull, window: &mut Window, cx: &mut Context<Self>) {
        self.run(Command::Pull, window, cx, |backend, root| {
            backend.pull(root)
        });
    }

    fn push(&mut self, _: &Push, window: &mut Window, cx: &mut Context<Self>) {
        self.run(Command::Push, window, cx, |backend, root| {
            backend.push(root)
        });
    }

    pub(crate) fn init_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(Command::Init, window, cx, |backend, root| {
            backend.init(root)
        });
    }

    /// Run one command on the repository: one at a time, its failure toasted with git's
    /// error line, and the panel re-read after it either way.
    fn run(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
        start: impl FnOnce(&dyn GitBackend, PathBuf) -> Answer<()>,
    ) {
        // `git init` is the one command that runs outside a repository.
        let listing_allows = match command {
            Command::Init => self.listing == Listing::NotARepository,
            _ => self.listing == Listing::Ready,
        };
        if self.is_running() || !listing_allows {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let answer = start(self.backend.as_ref(), root);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(answer).await;
            this.update_in(cx, |panel, window, cx| {
                panel.finish(command, result, window, cx)
            })
            .ok();
        });
        self.running = Some((command, task));
        cx.notify();
    }

    fn finish(
        &mut self,
        command: Command,
        result: Result<(), GitError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.running = None;
        if command == Command::SwitchBranch {
            self.finish_switch(result, window, cx);
            self.refresh(cx);
            return;
        }
        match result {
            Ok(()) => {
                let branch = self.branch.clone().unwrap_or_default();
                let done = match command {
                    Command::Commit => {
                        let count = self.checked_count();
                        // Every change went into the commit: the tree is clean and the
                        // list is about to go, so the keyboard moves to the panel root
                        // rather than vanish with it.
                        if count == self.rows.len() {
                            window.focus(&self.panel_focus, cx);
                        }
                        self.message
                            .update(cx, |message, cx| message.set_text("", cx));
                        // The next change list starts fully ticked again.
                        self.rows.iter_mut().for_each(|row| row.checked = true);
                        let files = if count == 1 {
                            "1 file".to_owned()
                        } else {
                            format!("{count} files")
                        };
                        Some(format!("Committed {files} on {branch}"))
                    }
                    Command::Push => Some(match &self.ahead {
                        Some(ahead) if ahead.commits > 0 => format!(
                            "Pushed {} to {}",
                            commits_phrase(ahead.commits),
                            ahead.upstream
                        ),
                        _ => "Pushed to the remote".to_owned(),
                    }),
                    _ => command.done().map(str::to_owned),
                };
                if let Some(done) = done {
                    self.toast(done, Severity::Success, cx);
                }
            }
            Err(error) => {
                self.toast(failure_message(command, &error), Severity::Error, cx);
            }
        }
        self.refresh(cx);
    }

    fn toast(&self, message: String, level: Severity, cx: &mut Context<Self>) {
        let shown = self.workspace.update(cx, |workspace, cx| {
            workspace.show_toast(message, level, None, cx);
        });
        if shown.is_err() {
            // Handled: the workspace closed with its window; nobody is left to tell.
        }
    }

    pub(crate) fn open_branch_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() || self.listing != Listing::Ready || self.branch_menu.is_some() {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let local = self.backend.branches(root.clone());
        let remote = self.backend.remote_branches(root);
        self.branch_menu_task = Some(cx.spawn_in(window, async move |this, cx| {
            let local = cx.background_executor().spawn(local).await;
            let remote = cx.background_executor().spawn(remote).await;
            this.update_in(cx, |panel, window, cx| {
                panel.branch_menu_task = None;
                // Remote branches are optional: a remote git cannot list must not keep
                // the user from switching between local ones.
                match local {
                    Ok(local) => {
                        let remote = remote.unwrap_or_else(|error| {
                            panel.toast(
                                format!(
                                    "Remote branches could not be listed: {}",
                                    error_reason(&error)
                                ),
                                Severity::Warning,
                                cx,
                            );
                            Vec::new()
                        });
                        panel.show_branch_menu(local, remote, window, cx);
                    }
                    Err(error) => panel.toast(
                        failure_message(Command::SwitchBranch, &error),
                        Severity::Error,
                        cx,
                    ),
                }
            })
            .ok();
        }));
    }

    fn show_branch_menu(
        &mut self,
        local: Vec<Branch>,
        remote: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| BranchPicker::new(local, remote, window, cx));
        let subscription = cx.subscribe_in(&menu, window, |this, menu, event, window, cx| {
            match event {
                BranchPickerEvent::Dismissed => this.close_branch_menu(window, cx),
                BranchPickerEvent::Confirmed(choice) => {
                    let choice = choice.clone();
                    this.run(
                        Command::SwitchBranch,
                        window,
                        cx,
                        move |backend, root| match choice {
                            BranchChoice::Switch(name) => backend.switch_branch(root, name),
                            BranchChoice::Track(remote) => backend.track_branch(root, remote),
                            BranchChoice::Create(name) => backend.create_branch(root, name),
                        },
                    );
                    let started = this
                        .running
                        .as_ref()
                        .is_some_and(|(command, _)| *command == Command::SwitchBranch);
                    if !started {
                        // Another command holds the repository: the choice did not run,
                        // so the menu says why and takes input again. `is_running` alone
                        // cannot tell, since the blocking command is itself running.
                        menu.update(cx, |menu, cx| {
                            menu.set_error(
                                Some(SharedString::new_static("Another git command is running")),
                                cx,
                            )
                        });
                    }
                }
            }
        });
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.branch_menu = Some(BranchMenu {
            menu,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn close_branch_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.branch_menu = None;
        window.focus(&self.dispatch_handle(), cx);
        cx.notify();
    }

    /// A switch landed: close the menu and tell the status bar, or show git's message
    /// inline under the list with the menu kept open (board 100:5158, state 3). Only a
    /// failure other than a dirty tree also toasts; with the menu gone, every one does.
    fn finish_switch(
        &mut self,
        result: Result<(), GitError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                self.close_branch_menu(window, cx);
                crate::branch_picker::announce_switch(cx);
            }
            Err(error) => {
                let reason = error_reason(&error);
                let dirty_tree = reason.contains("would be overwritten");
                let shown_inline = match &self.branch_menu {
                    Some(menu) => {
                        let message = SharedString::from(reason);
                        menu.menu
                            .update(cx, |menu, cx| menu.set_error(Some(message), cx));
                        true
                    }
                    None => false,
                };
                if !(shown_inline && dirty_tree) {
                    self.toast(
                        failure_message(Command::SwitchBranch, &error),
                        Severity::Error,
                        cx,
                    );
                }
            }
        }
    }
}

impl GitPanel {
    /// Whether the change list is drawn: a read repository with changes.
    fn shows_list(&self) -> bool {
        self.listing == Listing::Ready && !self.rows.is_empty()
    }

    /// The handle commands dispatch through: the list's when it is drawn, else the
    /// panel root's, which every state draws.
    fn dispatch_handle(&self) -> FocusHandle {
        if self.shows_list() {
            self.list_focus.clone()
        } else {
            self.panel_focus.clone()
        }
    }

    /// One header icon button dispatching `action` through the drawn handle.
    fn header_button(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        action: Box<dyn gpui::Action>,
        command: Command,
    ) -> AnyElement {
        let running = self.running.as_ref().map(|(command, _)| *command);
        let enabled = self.listing == Listing::Ready && running.is_none();
        let focus = self.dispatch_handle();
        let tooltip = Tooltip::for_action(label, action.as_ref());
        div()
            .debug_selector(move || id.to_owned())
            .child(
                IconButton::new(id, icon, tooltip)
                    .size(ButtonSize::Default)
                    .loading(running == Some(command))
                    .disabled(!enabled)
                    .on_click(move |_, window, cx| {
                        focus.dispatch_action(action.as_ref(), window, cx)
                    }),
            )
            .into_any_element()
    }
}

impl Focusable for GitPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.dispatch_handle()
    }
}

impl Panel for GitPanel {
    fn panel_id(&self) -> &'static str {
        PANEL_ID
    }

    fn title(&self, _cx: &App) -> SharedString {
        SharedString::new_static("Git")
    }

    fn icon(&self) -> IconName {
        IconName::GitBranch
    }

    fn position(&self, _cx: &App) -> DockPosition {
        DockPosition::Left
    }

    /// Fetch and Pull: icon buttons in the panel header (board 88:1127).
    fn header_actions(&self, _cx: &App) -> Vec<AnyElement> {
        vec![
            self.header_button(
                FETCH_BUTTON_ID,
                IconName::RotateCw,
                "Fetch",
                Box::new(Fetch),
                Command::Fetch,
            ),
            self.header_button(
                PULL_BUTTON_ID,
                IconName::Download,
                "Pull",
                Box::new(Pull),
                Command::Pull,
            ),
        ]
    }
}

/// The status letter of a change and its colour (board: M warning, A success, D error)
/// with the word assistive tech reads, so colour is never the only signal.
fn status_letter(kind: ChangeKind) -> (&'static str, Color, &'static str) {
    match kind {
        ChangeKind::Modified => ("M", Color::Warning, "modified"),
        ChangeKind::Added => ("A", Color::Success, "added"),
        ChangeKind::Untracked => ("A", Color::Success, "new file"),
        ChangeKind::Deleted => ("D", Color::Error, "deleted"),
        ChangeKind::Renamed => ("R", Color::Warning, "renamed"),
        ChangeKind::Conflicted => ("!", Color::Error, "conflicted"),
        ChangeKind::Invalid => ("!", Color::Error, "unreadable"),
    }
}

impl GitPanel {
    fn render_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index) else {
            return div().into_any_element();
        };
        let path = row.change.path.display().to_string();
        let label = row.label();
        let folder = row.folder();
        let (letter, color, meaning) = status_letter(row.change.kind);
        let selected = self.selected == Some(index);
        let list_focused = self.list_focus.is_focused(window);
        // The keyboard's row: the selected one, or the first while nothing is selected.
        let keyboard_row = list_focused && (selected || (self.selected.is_none() && index == 0));
        let checked = row.checked;
        let accessible = format!(
            "{label}, {meaning}, {path}, {}",
            if checked {
                "staged for commit"
            } else {
                "left out of the commit"
            }
        );
        let panel = cx.entity().downgrade();
        let row_id = ElementId::from(SharedString::from(row_selector(&row.change.path)));
        let colors = cx.theme().colors();
        div()
            .h(px_to_rems(ROW_PITCH_PX))
            .w_full()
            .child(
                h_flex()
                    .id(row_id.clone())
                    .role(Role::ListBoxOption)
                    .aria_selected(selected)
                    .aria_label(accessible)
                    .h(px_to_rems(ROW_HEIGHT_PX))
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .px(DynamicSpacing::Base04.rems(cx))
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .rounded_sm()
                    // The frame is reserved in every state, so selecting a row never
                    // shifts its contents.
                    .border_1()
                    .border_color(if keyboard_row {
                        colors.border_focused
                    } else {
                        colors.border_transparent
                    })
                    .cursor_pointer()
                    .hover(|row| row.bg(colors.ghost_element_hover))
                    .when(selected, |row| row.bg(colors.ghost_element_selected))
                    .tooltip(Tooltip::text(path.clone()).builder())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.selected = Some(index);
                        window.focus(&this.list_focus, cx);
                        cx.notify();
                    }))
                    .child(
                        div().flex_none().child(
                            Toggle::new(
                                ElementId::NamedChild(
                                    Arc::new(row_id),
                                    SharedString::new_static("check"),
                                ),
                                format!("Stage {label} for commit"),
                                ToggleState::from(checked),
                            )
                            .label_hidden()
                            .on_change(move |state, _window, cx| {
                                let changed = panel.update(cx, |panel, cx| {
                                    panel.set_checked(index, state.is_selected(), cx);
                                });
                                if changed.is_err() {
                                    // Handled: the panel closed with its window.
                                }
                            }),
                        ),
                    )
                    .child(
                        div().flex_none().w(px_to_rems(STATUS_COLUMN_PX)).child(
                            Label::new(letter)
                                .size(LabelSize::Small)
                                .color(color)
                                .content_font(),
                        ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(DynamicSpacing::Base08.rems(cx))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w_full()
                                    .min_w_0()
                                    .child(Label::new(label).size(LabelSize::Small).truncate()),
                            )
                            .when(!folder.is_empty(), |line| {
                                line.child(
                                    div().flex_1().min_w_0().child(
                                        Label::new(folder)
                                            .size(LabelSize::XSmall)
                                            .color(Color::Muted)
                                            .truncate(),
                                    ),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_branch_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        let known = self.branch.is_some();
        let branch = self.branch.clone().unwrap_or_else(|| "\u{2026}".to_owned());
        let enabled = self.listing == Listing::Ready && !self.is_running();
        let open = self.branch_menu.as_ref().map(|menu| menu.menu.clone());
        div()
            .relative()
            .w_full()
            .child(
                h_flex()
                    .id(BRANCH_SWITCHER_ID)
                    .debug_selector(|| BRANCH_SWITCHER_ID.to_owned())
                    .role(Role::ComboBox)
                    .aria_label(format!("Branch: {branch}. Switch branch"))
                    .aria_expanded(open.is_some())
                    .tab_stop(enabled)
                    .w_full()
                    .h(px_to_rems(SWITCHER_HEIGHT_PX))
                    .px(DynamicSpacing::Base08.rems(cx))
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .items_center()
                    .border_1()
                    .border_color(colors.border)
                    .rounded_sm()
                    .bg(colors.editor_background)
                    .focus(|style| style.border_color(colors.border_focused))
                    .when(enabled, |row| {
                        row.cursor_pointer()
                            .hover(|row| row.bg(colors.ghost_element_hover))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.open_branch_menu(window, cx);
                            }))
                    })
                    .child(
                        Icon::new(IconName::GitBranch)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(branch)
                                .truncate()
                                .when(!known, |label| label.color(Color::Muted)),
                        ),
                    )
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    ),
            )
            .children(open.map(|menu| {
                // `floating_menu`'s layer, with the menu stretched to the branch row's
                // width (the board's 231 px popover).
                div()
                    .absolute()
                    .top(px_to_rems(SWITCHER_HEIGHT_PX))
                    .left_0()
                    .w_full()
                    .child(
                        deferred(
                            anchored()
                                .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                                .child(v_flex().w(px_to_rems(BRANCH_ROW_WIDTH_PX)).child(menu)),
                        )
                        .with_priority(1),
                    )
            }))
            .into_any_element()
    }

    fn render_section_label(&self) -> AnyElement {
        h_flex()
            .w_full()
            .h(px_to_rems(SECTION_LABEL_HEIGHT_PX))
            .items_center()
            .child(
                Label::new(format!("CHANGES ({})", self.rows.len()))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn render_commit_area(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        let running = self.running.as_ref().map(|(command, _)| *command);
        let message_focused = self
            .message
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx);
        let focus = self.dispatch_handle();
        let push_enabled = self.listing == Listing::Ready && running.is_none();
        v_flex()
            .w_full()
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(
                div()
                    .w_full()
                    .h(px_to_rems(MESSAGE_HEIGHT_PX))
                    .py(DynamicSpacing::Base06.rems(cx))
                    .px(DynamicSpacing::Base04.rems(cx))
                    .border_1()
                    .rounded_sm()
                    .bg(colors.editor_background)
                    .border_color(if message_focused {
                        colors.border_focused
                    } else {
                        colors.border
                    })
                    .child(self.message.clone()),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(|| COMMIT_BUTTON_ID.to_owned())
                            .child(
                                Button::new(COMMIT_BUTTON_ID, commit_label(self.checked_count()))
                                    .style(ButtonStyle::Filled)
                                    .size(ButtonSize::Medium)
                                    .full_width()
                                    .align_start()
                                    .start_icon(Icon::new(IconName::Check))
                                    .tooltip(Tooltip::for_action(
                                        "Commit the checked files",
                                        &Commit,
                                    ))
                                    .loading(running == Some(Command::Commit))
                                    .disabled(!self.can_commit(cx))
                                    .on_click({
                                        let focus = focus.clone();
                                        move |_, window, cx| {
                                            focus.dispatch_action(&Commit, window, cx)
                                        }
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .debug_selector(|| PUSH_BUTTON_ID.to_owned())
                            .child(
                                Button::new(PUSH_BUTTON_ID, "Push")
                                    .style(ButtonStyle::Outlined)
                                    .size(ButtonSize::Medium)
                                    .start_icon(Icon::new(IconName::Upload))
                                    .tooltip(Tooltip::for_action("Push", &Push))
                                    .loading(running == Some(Command::Push))
                                    .disabled(!push_enabled)
                                    .on_click(move |_, window, cx| {
                                        focus.dispatch_action(&Push, window, cx)
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// The clean state (board 88:1127, state 3): the tree is clean, and a full-width
    /// Push while HEAD leads its upstream.
    fn render_clean_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.running.as_ref().map(|(command, _)| *command);
        let ahead = self.ahead.as_ref().map_or(0, |ahead| ahead.commits);
        let focus = self.dispatch_handle();
        v_flex()
            .w_full()
            .gap(DynamicSpacing::Base08.rems(cx))
            .child(
                div().debug_selector(|| CLEAN_STATE_ID.to_owned()).child(
                    Label::new(clean_message(self.ahead.as_ref()))
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                ),
            )
            .when(ahead > 0, |state| {
                state.child(
                    div()
                        .w_full()
                        .debug_selector(|| PUSH_BUTTON_ID.to_owned())
                        .child(
                            Button::new(PUSH_BUTTON_ID, format!("Push {}", commits_phrase(ahead)))
                                .style(ButtonStyle::Outlined)
                                .size(ButtonSize::Medium)
                                .full_width()
                                .start_icon(Icon::new(IconName::Upload))
                                .tooltip(Tooltip::for_action("Push", &Push))
                                .loading(running == Some(Command::Push))
                                .disabled(running.is_some())
                                .on_click(move |_, window, cx| {
                                    focus.dispatch_action(&Push, window, cx)
                                }),
                        ),
                )
            })
            .into_any_element()
    }

    /// A state that is a title and a muted explanation: not a repository, no workspace.
    fn render_message(
        &self,
        title: &'static str,
        description: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .w_full()
            .gap(DynamicSpacing::Base06.rems(cx))
            .debug_selector(|| EMPTY_STATE_ID.to_owned())
            .child(
                div()
                    .debug_selector(|| format!("{EMPTY_STATE_ID}-title"))
                    .child(Label::new(title).size(LabelSize::Small)),
            )
            .child(
                Label::new(description)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    /// The error state (board 88:1127, state 6): git's first error line and Try again.
    fn render_error(&self, reason: SharedString, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .w_full()
            .gap(DynamicSpacing::Base08.rems(cx))
            .debug_selector(|| EMPTY_STATE_ID.to_owned())
            .child(
                div()
                    .debug_selector(|| format!("{EMPTY_STATE_ID}-title"))
                    .child(Label::new("Git could not read this repository").size(LabelSize::Small)),
            )
            .child(
                div().debug_selector(|| ERROR_REASON_ID.to_owned()).child(
                    Label::new(reason)
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                ),
            )
            .child(
                div().debug_selector(|| TRY_AGAIN_ID.to_owned()).child(
                    Button::new(TRY_AGAIN_ID, "Try again")
                        .style(ButtonStyle::Outlined)
                        .size(ButtonSize::Medium)
                        .start_icon(Icon::new(IconName::RotateCw))
                        .disabled(self.is_running() || self.refreshing.is_some())
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.refresh(cx);
                        })),
                ),
            )
            .into_any_element()
    }

    /// Board 88:1489: offer `git init` under the not-a-repository description. The
    /// button is a tab stop that Enter and Space activate, labelled by its text.
    fn render_init(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.running.as_ref().map(|(command, _)| *command);
        v_flex()
            .w_full()
            .items_start()
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(
                div().debug_selector(|| INIT_BUTTON_ID.to_owned()).child(
                    Button::new(INIT_BUTTON_ID, "Initialize Git repository")
                        .style(ButtonStyle::Filled)
                        .size(ButtonSize::Compact)
                        .loading(running == Some(Command::Init))
                        .disabled(running.is_some())
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.init_repository(window, cx);
                        })),
                ),
            )
            .child(
                Label::new("Runs git init in this folder. Nothing is committed until you commit.")
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    fn render_secrets_note(&self) -> AnyElement {
        Label::new(
            "Secrets never appear here: secret values live in the OS keychain, not in the workspace files.",
        )
        .size(LabelSize::XSmall)
        .color(Color::Muted)
        .into_any_element()
    }

    /// The list and the commit area, with exactly the rows' 8 px pitch gap between the
    /// last row and the message box.
    fn render_changes(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // Row counts beyond u16 are clamped: the list scrolls long before that.
        let row_count = u16::try_from(self.rows.len()).unwrap_or(u16::MAX);
        let list_height = f32::from(row_count) * ROW_PITCH_PX;
        let rows = Arc::clone(&self.row_paths);
        let commit_area = self.render_commit_area(window, cx);
        v_flex()
            .w_full()
            .flex_shrink_1()
            .min_h_0()
            .child(
                div()
                    .id("git-panel-list-area")
                    .debug_selector(|| LIST_SELECTOR.to_owned())
                    .key_context(LIST_KEY_CONTEXT)
                    .track_focus(&self.list_focus)
                    .role(Role::ListBox)
                    .aria_label("Changes")
                    .on_action(cx.listener(Self::select_next))
                    .on_action(cx.listener(Self::select_previous))
                    .on_key_down(cx.listener(Self::on_list_key_down))
                    .w_full()
                    // As tall as its rows (the commit area follows them), and shrinking
                    // to scroll when they outgrow the panel.
                    .h(px_to_rems(list_height))
                    .flex_shrink_1()
                    .min_h_0()
                    .child(VirtualList::new(
                        "git-panel-rows",
                        self.rows.len(),
                        move |index| match rows.get(index) {
                            Some(path) => ElementId::from(SharedString::from(format!(
                                "git-row-{}",
                                path.display()
                            ))),
                            None => ElementId::from(SharedString::from(format!(
                                "git-row-missing-{index}"
                            ))),
                        },
                        cx.processor(|this, index: usize, window, cx| {
                            this.render_row(index, window, cx)
                        }),
                    )),
            )
            .child(div().flex_none().child(commit_area))
            .into_any_element()
    }

    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let known_branch = self.branch.is_some();
        match self.listing.clone() {
            Listing::NoWorkspace => vec![self.render_message(
                "No workspace open",
                "Open a workspace folder to see its changes.".to_owned(),
                cx,
            )],
            Listing::NotARepository => vec![
                self.render_message(
                    "Not a Git repository",
                    "This workspace folder is not tracked by Git, so there is nothing to commit or push."
                        .to_owned(),
                    cx,
                ),
                self.render_init(cx),
            ],
            Listing::Loading => {
                // The branch row shows from the first read on, "…" until git answers.
                let mut body = vec![self.render_branch_row(cx)];
                body.push(
                    div()
                        .debug_selector(|| LOADING_ID.to_owned())
                        .child(
                            Label::new("Reading repository\u{2026}")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .into_any_element(),
                );
                body
            }
            Listing::Failed(reason) => {
                let mut body = Vec::new();
                if known_branch {
                    body.push(self.render_branch_row(cx));
                }
                body.push(self.render_error(reason, cx));
                body
            }
            Listing::Ready => {
                let mut body = vec![self.render_branch_row(cx), self.render_section_label()];
                if self.rows.is_empty() {
                    body.push(self.render_clean_state(cx));
                } else {
                    body.push(self.render_changes(window, cx));
                }
                body
            }
        }
    }
}

impl Render for GitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.render_body(window, cx);
        v_flex()
            .id("git-panel")
            .track_focus(&self.panel_focus)
            .aria_label(SharedString::new_static("Git"))
            .on_action(cx.listener(Self::commit))
            .on_action(cx.listener(Self::fetch))
            .on_action(cx.listener(Self::pull))
            .on_action(cx.listener(Self::push))
            .on_action(cx.listener(Self::stage_selected))
            .on_action(cx.listener(Self::unstage_selected))
            .on_action(cx.listener(Self::show_item_diff))
            .size_full()
            .font_ui(cx)
            .p(DynamicSpacing::Base08.rems(cx))
            .gap(DynamicSpacing::Base08.rems(cx))
            .children(body)
            .child(self.render_secrets_note())
    }
}

/// The app-wide wiring: the windows already carrying a panel and the subscriptions.
#[derive(Default)]
struct PanelWiring {
    started: bool,
    registered: Vec<EntityId>,
    subscriptions: Vec<Subscription>,
}

impl Global for PanelWiring {}

/// Register the Git panel in every workspace window's left dock and answer
/// `git::TogglePanel`.
pub(crate) fn init(cx: &mut App) {
    if cx.default_global::<PanelWiring>().started {
        return;
    }
    cx.default_global::<PanelWiring>().started = true;
    cx.on_action(toggle_panel);
    let subscription = cx.observe_new::<Workspace>(|_workspace, _window, cx| {
        let workspace = cx.entity();
        // Deferred: the window is on the update stack while its workspace is created.
        cx.defer(move |cx| {
            register(&workspace, Arc::new(GitCli), cx);
        });
    });
    cx.default_global::<PanelWiring>()
        .subscriptions
        .push(subscription);
}

/// Register one panel for `workspace`, at most once, following its open workspace.
pub(crate) fn register(
    workspace: &Entity<Workspace>,
    backend: Arc<dyn GitBackend>,
    cx: &mut App,
) -> Option<Entity<GitPanel>> {
    let workspace_id = workspace.entity_id();
    if cx
        .default_global::<PanelWiring>()
        .registered
        .contains(&workspace_id)
    {
        return None;
    }
    let panel = cx.with_window(workspace_id, |window, cx| {
        let panel = cx.new(|cx| GitPanel::new(backend, workspace.downgrade(), window, cx));
        if let Some(open) = WorkspaceOpen::for_window(workspace_id, cx) {
            panel.update(cx, |panel, cx| panel.watch_open(&open, cx));
        }
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
        });
        panel
    })?;
    cx.default_global::<PanelWiring>()
        .registered
        .push(workspace_id);
    let release = cx.observe_release(workspace, move |_workspace, cx| {
        cx.default_global::<PanelWiring>()
            .registered
            .retain(|registered| *registered != workspace_id);
    });
    cx.default_global::<PanelWiring>()
        .subscriptions
        .push(release);
    Some(panel)
}

/// `git::TogglePanel`: show the Git panel in the active window's sidebar, or hide the
/// sidebar when the Git panel is already the one showing.
fn toggle_panel(_: &TogglePanel, cx: &mut App) {
    let Some(window_handle) = workspace::action_window(cx) else {
        return;
    };
    // Deferred: the dispatch runs with the window on the update stack.
    cx.defer(move |cx| {
        let toggled = window_handle.update(cx, |root, window, cx| {
            let Ok(workspace) = root.downcast::<Workspace>() else {
                return;
            };
            let dock = workspace.read(cx).left_dock().clone();
            dock.update(cx, |dock, cx| {
                if dock.is_open() && dock.active_panel_id(cx) == Some(PANEL_ID) {
                    dock.set_open(false, cx);
                } else {
                    dock.show_panel(PANEL_ID, window, cx);
                }
            });
        });
        if toggled.is_err() {
            // Handled: the window closed before the action ran.
        }
    });
}

#[cfg(test)]
#[path = "panel_failure_message_tests.rs"]
mod failure_message_tests;

#[cfg(test)]
#[path = "panel_remote_listing_tests.rs"]
mod remote_listing_tests;

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "panel_commit_button_tests.rs"]
mod commit_button_tests;
