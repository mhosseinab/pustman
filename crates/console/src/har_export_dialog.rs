//! The Console's Export HAR dialog (REQ-CON-05): board "SPEC · Console · Export HAR"
//! (94:8414), a 480 px [`ui::Modal`] over the workspace's scrim.
//!
//! The dialog picks the scope (the selected entry, or every entry) and where the file
//! goes. It keeps only cheap counts; the HAR text is built by
//! [`crate::har::export_har`] (redaction and JSON included) on the background task that
//! writes it, through a temp file in the target's folder,
//! fsynced and renamed into place, so a failed write never truncates the user's old
//! file. Success and failure both end in a toast (AGENTS.md › errors reach the user).
//!
//! Two states, as the board draws them:
//! 1. default: an info banner says secrets are masked; the button reads "Export".
//! 3. the masker refused some values ([`crate::har::HarExport::warning`]): a warning
//!    banner shows that text and the button reads "Export anyway".
//!
//! `Decision:` the console store keeps only redacted entries, so there are no secret
//! values to restore: "Include secret values" is drawn disabled with the reason in its
//! label, and the export always masks (no include-secrets confirm state). The panel
//! opens the dialog with an empty [`SecretValues`] (credential headers and URL userinfo
//! are still masked again here); the dialog takes the set as a parameter, so a caller
//! that has one gets the refusal warning too.
//!
//! Keyboard (board behaviour): focus starts on the scope control. Inside the
//! [`HAR_EXPORT_CONTEXT`] key context Enter is [`ui::Activate`] (export) and Escape is
//! [`ui::Cancel`] (close) — the component actions the menu binds. On the scope control
//! Enter is rebound to [`ExportHar`], because the bar answers `Activate` itself. On
//! Browse and the footer buttons Enter passes on to GPUI's synthesized click.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use api_model::SecretValues;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, Role,
    Subscription, Task, WeakEntity, Window,
};
use pustman_actions::console::ExportHar;
use ui::prelude::*;
use ui::{Activate, Cancel};
use workspace::{ModalView, Workspace};

use crate::ConsoleEntry;
use crate::har::{HarExport, export_har};

/// The file name the board suggests.
const SUGGESTED_FILE_NAME: &str = "pustman-console.har";
const TITLE: &str = "Export HAR";
const MASKED_NOTICE: &str = "Secret values and Authorization headers are masked in the file.";
pub(crate) const EXPORT_LABEL: &str = "Export";
pub(crate) const EXPORT_ANYWAY_LABEL: &str = "Export anyway";
pub(crate) const INCLUDE_SECRETS_LABEL: &str =
    "Include secret values — unavailable: Console stores masked values only";
/// The inline message when the scope holds nothing HAR can record.
pub(crate) const NO_ENTRIES_MESSAGE: &str = "No HTTP entries to export";
pub(crate) const NO_ENTRIES_SELECTOR: &str = "har-export-no-entries";
/// The dialog's key context.
pub const HAR_EXPORT_CONTEXT: &str = "HarExportDialog";
/// Test hooks for the two footer buttons.
pub(crate) const CONFIRM_SELECTOR: &str = "har-export-confirm";
pub(crate) const CANCEL_SELECTOR: &str = "har-export-cancel";

/// Which entries go into the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HarScope {
    /// The entry the Console has expanded.
    Selected,
    /// Every entry the Console holds.
    All,
}

/// The Export HAR dialog.
pub struct HarExportDialog {
    focus_handle: FocusHandle,
    selected: Option<ConsoleEntry>,
    /// Shared with the write task, so confirming does not copy every entry again.
    all: Arc<[ConsoleEntry]>,
    secrets: Arc<SecretValues>,
    /// The masker's refusal text, if any; it depends on the secrets alone.
    warning: Option<String>,
    selected_count: usize,
    all_count: usize,
    scope: HarScope,
    scope_bar: Entity<TabBar>,
    path: PathBuf,
    /// The write in flight: Export is disabled while it runs, and dropping the dialog
    /// does not cancel a write the user confirmed (it is detached once it lands).
    exporting: bool,
    workspace: WeakEntity<Workspace>,
    _browse: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl HarExportDialog {
    /// A dialog over `all` entries, with `selected` as the expanded one (if any). The
    /// scope starts on the selected entry when there is one, else on every entry.
    pub fn new(
        selected: Option<ConsoleEntry>,
        all: Vec<ConsoleEntry>,
        secrets: SecretValues,
        path: PathBuf,
        workspace: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = if selected.is_some() {
            HarScope::Selected
        } else {
            HarScope::All
        };
        let selected_count = http_count(selected.as_slice());
        let all_count = http_count(&all);
        let all_label = format!("All entries ({all_count})");
        let has_selection = selected.is_some();
        let scope_bar = cx.new(|cx| {
            let mut bar = TabBar::new(cx).segmented().with_tabs(vec![
                Tab::new("har-scope-selected", "Selected entry").disabled(!has_selection),
                Tab::new("har-scope-all", all_label),
            ]);
            if scope == HarScope::All {
                bar.set_selected(1, cx);
            }
            bar
        });
        let subscriptions = vec![cx.subscribe(&scope_bar, Self::on_scope_event)];
        // The warning depends only on the secrets, so an export of no entries yields it
        // without redacting or serializing anything.
        let warning = export_har(&[], &secrets, false).warning;
        Self {
            focus_handle: cx.focus_handle(),
            selected,
            all: all.into(),
            secrets: Arc::new(secrets),
            warning,
            selected_count,
            all_count,
            scope,
            scope_bar,
            path,
            exporting: false,
            workspace,
            _browse: None,
            _subscriptions: subscriptions,
        }
    }

    /// The dialog's key bindings; [`crate::init`] calls this. The `TabBar` binding is
    /// as deep as the bar's own Enter and registered later, so it wins there.
    pub(crate) fn bind_keys(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("enter", Activate, Some(HAR_EXPORT_CONTEXT)),
            KeyBinding::new("escape", Cancel, Some(HAR_EXPORT_CONTEXT)),
            KeyBinding::new(
                "enter",
                ExportHar,
                Some(&format!("{HAR_EXPORT_CONTEXT} > TabBar")),
            ),
        ]);
    }

    /// Where the file goes by default: `~/Downloads/pustman-console.har`, or the working
    /// directory when there is no home folder. A name already taken there gets a number
    /// (`pustman-console (2).har`), so a second export never overwrites the first.
    pub fn default_path() -> PathBuf {
        let directory = std::env::home_dir()
            .map(|home| home.join("Downloads"))
            .filter(|downloads| downloads.is_dir())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        first_free_path(&directory)
    }

    fn on_scope_event(&mut self, bar: Entity<TabBar>, event: &TabBarEvent, cx: &mut Context<Self>) {
        let index = match event {
            TabBarEvent::Selected { index } | TabBarEvent::Activated { index } => *index,
        };
        if index != bar.read(cx).selected() {
            return;
        }
        let scope = if index == 0 {
            HarScope::Selected
        } else {
            HarScope::All
        };
        self.set_scope(scope, cx);
    }

    /// Export the selected entry or every entry.
    pub fn set_scope(&mut self, scope: HarScope, cx: &mut Context<Self>) {
        // The arrows can land on the disabled "Selected entry" segment; with nothing
        // selected the scope stays on every entry.
        let scope = if self.selected.is_none() {
            HarScope::All
        } else {
            scope
        };
        self.scope = scope;
        let index = usize::from(scope == HarScope::All);
        self.scope_bar.update(cx, |bar, cx| {
            if bar.selected() != index {
                bar.set_selected(index, cx);
            }
        });
        cx.notify();
    }

    /// The scope the export uses.
    pub fn scope(&self) -> HarScope {
        self.scope
    }

    /// The file the export writes.
    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = path;
        cx.notify();
    }

    /// The primary button's label for the current state (board states 1 and 3).
    pub fn confirm_label(&self) -> &'static str {
        if self.warning.is_some() {
            EXPORT_ANYWAY_LABEL
        } else {
            EXPORT_LABEL
        }
    }

    /// The banner the dialog shows: its text and severity.
    pub fn banner(&self) -> (SharedString, Severity) {
        if let Some(warning) = &self.warning {
            (warning.clone().into(), Severity::Warning)
        } else {
            (SharedString::new_static(MASKED_NOTICE), Severity::Info)
        }
    }

    /// How many HTTP entries the current scope exports.
    pub fn scoped_count(&self) -> usize {
        match self.scope {
            HarScope::Selected => self.selected_count,
            HarScope::All => self.all_count,
        }
    }

    /// Whether Export is enabled: something to export and no write in flight.
    pub fn can_export(&self) -> bool {
        !self.exporting && self.scoped_count() > 0
    }

    fn confirm(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // Enter on Browse or a footer button belongs to that control's synthesized click.
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
            return;
        }
        self.export(cx);
    }

    fn confirm_from_scope(&mut self, _: &ExportHar, _window: &mut Window, cx: &mut Context<Self>) {
        self.export(cx);
    }

    fn cancel_action(&mut self, _: &Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let directory = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let chosen = cx.prompt_for_new_path(&directory, Some(SUGGESTED_FILE_NAME));
        let workspace = self.workspace.clone();
        self._browse = Some(cx.spawn(async move |this, cx| {
            let failure = match chosen.await {
                Ok(Ok(Some(path))) => {
                    if this.update(cx, |this, cx| this.set_path(path, cx)).is_err() {
                        // Handled: the dialog closed while the save dialog was up.
                    }
                    return;
                }
                Ok(Ok(None)) => return,
                Ok(Err(error)) => format!("Could not open the save dialog — {error}"),
                Err(_canceled) => String::from("The save dialog did not return a file name"),
            };
            toast(&workspace, failure, Severity::Error, cx);
        }));
    }

    /// Write the prepared HAR off the main thread, then report: success dismisses the
    /// dialog with a toast naming the file; a failure toasts the reason and keeps the
    /// dialog open so another path can be chosen.
    pub fn export(&mut self, cx: &mut Context<Self>) {
        if !self.can_export() {
            return;
        }
        self.exporting = true;
        cx.notify();
        let selected = match self.scope {
            HarScope::Selected => self.selected.clone(),
            HarScope::All => None,
        };
        let all = Arc::clone(&self.all);
        let secrets = Arc::clone(&self.secrets);
        let path = self.path.clone();
        let count = self.scoped_count();
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let written = cx
                .background_spawn(async move {
                    let entries = match &selected {
                        Some(entry) => std::slice::from_ref(entry),
                        None => &all[..],
                    };
                    let HarExport {
                        json,
                        skipped_sessions,
                        ..
                    } = export_har(entries, &secrets, false);
                    write_atomic(&target, json.as_bytes()).map(|()| skipped_sessions)
                })
                .await;
            match written {
                Ok(skipped) => {
                    toast(
                        &workspace,
                        success_message(count, skipped, &path),
                        Severity::Success,
                        cx,
                    );
                    if this.update(cx, |_, cx| cx.emit(DismissEvent)).is_err() {
                        // Handled: the dialog is already gone.
                    }
                }
                Err(reason) => {
                    toast(
                        &workspace,
                        format!("Could not export HAR: {reason}"),
                        Severity::Error,
                        cx,
                    );
                    if this
                        .update(cx, |this, cx| {
                            this.exporting = false;
                            cx.notify();
                        })
                        .is_err()
                    {
                        // Handled: the dialog is already gone.
                    }
                }
            }
        })
        .detach();
    }
}

/// The entries HAR records: HTTP exchanges with a request on the wire.
fn http_count(entries: &[ConsoleEntry]) -> usize {
    entries
        .iter()
        .filter(|entry| entry.protocol == "http" && !entry.raw_request.is_empty())
        .count()
}

/// The first of `pustman-console.har`, `pustman-console (2).har`, … not taken in
/// `directory`. After many taken names it settles on the plain name; the user still sees
/// the path in the dialog before anything is written.
fn first_free_path(directory: &Path) -> PathBuf {
    let plain = directory.join(SUGGESTED_FILE_NAME);
    let stem = SUGGESTED_FILE_NAME.trim_end_matches(".har");
    std::iter::once(plain.clone())
        .chain((2..=999).map(|number| directory.join(format!("{stem} ({number}).har"))))
        .find(|candidate| !candidate.exists())
        .unwrap_or(plain)
}

/// `path` as the dialog shows it: under the home folder it reads `~/…`.
fn path_label(path: &Path) -> String {
    match std::env::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf))
    {
        Some(relative) => format!("~{}{}", std::path::MAIN_SEPARATOR, relative.display()),
        None => path.display().to_string(),
    }
}

/// The success toast: the board's "Exported 6 entries to pustman-console.har", plus the
/// protocol sessions HAR could not hold.
fn success_message(count: usize, skipped: usize, path: &Path) -> String {
    let noun = if count == 1 { "entry" } else { "entries" };
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let mut message = format!("Exported {count} {noun} to {file}");
    if skipped > 0 {
        let sessions = if skipped == 1 { "session" } else { "sessions" };
        message.push_str(&format!(
            " — skipped {skipped} protocol {sessions} HAR cannot hold"
        ));
    }
    message
}

fn toast(
    workspace: &WeakEntity<Workspace>,
    message: String,
    level: Severity,
    cx: &mut gpui::AsyncApp,
) {
    if workspace
        .update(cx, |workspace, cx| {
            workspace.show_toast(message, level, None, cx);
        })
        .is_err()
    {
        // Handled: the workspace closed with its window; no one is left to tell.
    }
}

/// Write `bytes` to `target` through a temp file in the same folder, fsynced and renamed
/// into place (the `collections_panel` export's write).
fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let directory = match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let fail = |error: &dyn std::fmt::Display| format!("{}: {error}", target.display());
    let mut temp = tempfile::NamedTempFile::new_in(directory).map_err(|error| fail(&error))?;
    temp.write_all(bytes).map_err(|error| fail(&error))?;
    temp.as_file().sync_all().map_err(|error| fail(&error))?;
    temp.persist(target).map_err(|error| fail(&error.error))?;
    Ok(())
}

impl Render for HarExportDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (banner_text, severity) = self.banner();
        div()
            .id("har-export-dialog")
            .key_context(HAR_EXPORT_CONTEXT)
            .track_focus(&self.focus_handle)
            .role(Role::Dialog)
            .aria_label(SharedString::new_static(TITLE))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::confirm_from_scope))
            .on_action(cx.listener(Self::cancel_action))
            .child(
                Modal::new(SharedString::new_static(TITLE))
                    .content(
                        v_flex()
                            .gap(DynamicSpacing::Base08.rems(cx))
                            .child(
                                Label::new("Entries")
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            )
                            .child(h_flex().child(self.scope_bar.clone()))
                            .children((self.scoped_count() == 0).then(|| {
                                div()
                                    .debug_selector(|| NO_ENTRIES_SELECTOR.to_owned())
                                    .child(
                                        Label::new(NO_ENTRIES_MESSAGE)
                                            .size(LabelSize::Small)
                                            .color(Color::Muted),
                                    )
                            }))
                            .child(
                                Toggle::new(
                                    "har-include-secrets",
                                    INCLUDE_SECRETS_LABEL,
                                    ToggleState::Unselected,
                                )
                                .disabled(true),
                            )
                            .child(Banner::new("har-export-banner", banner_text).severity(severity))
                            .child(
                                Label::new("Save to")
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(DynamicSpacing::Base08.rems(cx))
                                    .px(DynamicSpacing::Base08.rems(cx))
                                    .py(DynamicSpacing::Base04.rems(cx))
                                    .border_1()
                                    .border_color(cx.theme().colors().border)
                                    .rounded_sm()
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Label::new(path_label(&self.path))
                                                .content_font()
                                                .truncate(),
                                        ),
                                    )
                                    .child(
                                        Button::new("har-export-browse", "Browse…")
                                            .style(ButtonStyle::Outlined)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.browse(cx)),
                                            ),
                                    ),
                            ),
                    )
                    .footer(
                        h_flex()
                            .justify_end()
                            .gap(DynamicSpacing::Base08.rems(cx))
                            .child(
                                div().debug_selector(|| CANCEL_SELECTOR.to_owned()).child(
                                    Button::new("har-export-cancel", "Cancel")
                                        .style(ButtonStyle::Outlined)
                                        .size(ButtonSize::Medium)
                                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                                ),
                            )
                            .child(
                                div().debug_selector(|| CONFIRM_SELECTOR.to_owned()).child(
                                    Button::new("har-export-confirm", self.confirm_label())
                                        .style(ButtonStyle::Filled)
                                        .size(ButtonSize::Medium)
                                        .start_icon(Icon::new(IconName::Upload))
                                        .disabled(!self.can_export())
                                        .on_click(cx.listener(|this, _, _, cx| this.export(cx))),
                                ),
                            ),
                    ),
            )
    }
}

impl Focusable for HarExportDialog {
    /// The scope control: where the modal layer puts focus on open (board behaviour).
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.scope_bar.focus_handle(cx)
    }
}

impl EventEmitter<DismissEvent> for HarExportDialog {}

impl ModalView for HarExportDialog {}

#[cfg(test)]
#[path = "har_export_dialog_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "har_export_dialog_path_tests.rs"]
mod path_tests;

#[cfg(test)]
#[path = "har_export_dialog_role_tests.rs"]
mod role_tests;
