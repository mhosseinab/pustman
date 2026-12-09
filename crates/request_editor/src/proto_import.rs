//! "Import .proto files" (REQ-GRPC-01, PRD §6.1 `protos/`): the files the user picks are
//! copied into the workspace's `protos/` folder, keeping their paths relative to the
//! folder they share, and the request then loads its service definitions from there
//! (`ProtoFiles` with `import_paths = ["protos"]`). The copies are ordinary workspace
//! files, committed with it like any other.
//!
//! - The copy runs on a background task through `workspace_store::write_workspace_file`,
//!   which refuses any path through a symlink so nothing lands outside the workspace.
//! - A file that already exists with other content is a collision: the shared confirm
//!   [`Modal`] asks before anything is overwritten, with Cancel focused so Enter never
//!   overwrites. Cancel copies nothing. The copy task checks the collisions again and
//!   aborts with a toast if they changed after the user answered.
//! - Two chosen files whose destinations differ only in case refuse the import: on a
//!   case-insensitive disk one would silently overwrite the other.
//! - Every failure is a toast naming the file.
//!
//! `Decision:` an import adds the imported files to the request's `.proto` list (a file
//! already listed stays once); an identical file already in `protos/` is not a collision
//! and is simply kept.
//! `Decision:` the platform dialog cannot filter by extension, so a chosen file that is
//! not a `.proto` refuses the whole import with a toast naming it.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use api_model::DescriptorSource;
use gpui::{
    App, AppContext as _, Context, DismissEvent, EventEmitter, FocusHandle, Focusable,
    PathPromptOptions, Task, WeakEntity, Window, div,
};
use ui::prelude::*;
use workspace::{ModalView, Workspace};

use super::GrpcEditor;
use super::grpc_descriptors::{PROTO_SOURCE_INDEX, source_path_text};
use crate::save::show_toast;

/// The workspace folder imported `.proto` files go to, and the request's import path.
pub const PROTOS_DIR: &str = "protos";

/// Test hook: the overwrite confirm.
pub const PROTO_IMPORT_CONFIRM_SELECTOR: &str = "grpc-proto-import-confirm";

/// How many colliding file names the confirm lists before "and N more".
const LISTED_COLLISIONS: usize = 5;

/// The import in flight, if any; replacing it cancels the older one.
#[derive(Default)]
pub(super) struct ProtoImport {
    task: Option<Task<()>>,
}

/// One file to copy: where it is and where it goes, relative to the workspace root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedCopy {
    pub source: PathBuf,
    /// `protos/…` with `/` separators, as the request stores it.
    pub destination: String,
}

/// Where each chosen file goes under `protos/`: its path relative to the deepest folder
/// all the chosen files share. The error names the file that cannot be imported.
pub fn plan_import(chosen: &[PathBuf]) -> Result<Vec<PlannedCopy>, String> {
    let Some(first) = chosen.first() else {
        return Ok(Vec::new());
    };
    for file in chosen {
        if file.extension().and_then(|extension| extension.to_str()) != Some("proto") {
            return Err(format!(
                "Could not import {} — only .proto files can be imported",
                file.display()
            ));
        }
    }
    let mut ancestor = first.parent().map(Path::to_path_buf).unwrap_or_default();
    for file in chosen {
        while !file.starts_with(&ancestor) {
            match ancestor.parent() {
                Some(parent) => ancestor = parent.to_path_buf(),
                None => break,
            }
        }
    }
    let plan = chosen
        .iter()
        .map(|file| {
            let escapes = || {
                format!(
                    "Could not import {} — its path leaves the protos folder",
                    file.display()
                )
            };
            let relative = file.strip_prefix(&ancestor).map_err(|_| escapes())?;
            let mut parts = vec![PROTOS_DIR];
            for component in relative.components() {
                let Component::Normal(part) = component else {
                    return Err(escapes());
                };
                let part = part.to_str().ok_or_else(|| {
                    format!(
                        "Could not import {} — its name is not valid UTF-8",
                        file.display()
                    )
                })?;
                parts.push(part);
            }
            Ok(PlannedCopy {
                source: file.clone(),
                destination: parts.join("/"),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut folded: BTreeMap<String, &PlannedCopy> = BTreeMap::new();
    for copy in &plan {
        if let Some(other) = folded.insert(copy.destination.to_lowercase(), copy) {
            return Err(format!(
                "Could not import {} and {} — their names differ only in case",
                other.source.display(),
                copy.source.display()
            ));
        }
    }
    Ok(plan)
}

fn store_error(error: workspace_store::SaveError) -> String {
    match error {
        workspace_store::SaveError::Io(error) => error.to_string(),
        other => other.to_string(),
    }
}

/// The planned destinations that already exist under `root` with other content.
pub fn collisions(root: &Path, plan: &[PlannedCopy]) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for copy in plan {
        let existing =
            match workspace_store::read_workspace_file(root, Path::new(&copy.destination)) {
                Ok(Some(existing)) => existing,
                Ok(None) => continue,
                Err(error) => {
                    return Err(format!(
                        "Could not read {} — {}",
                        copy.destination,
                        store_error(error)
                    ));
                }
            };
        let incoming = std::fs::read(&copy.source)
            .map_err(|error| format!("Could not read {} — {error}", copy.source.display()))?;
        if existing != incoming {
            found.push(copy.destination.clone());
        }
    }
    Ok(found)
}

/// Copy every planned file under `root`, each through an atomic write, unless the
/// collisions are no longer the `confirmed` ones the user answered for.
pub fn copy_all(root: &Path, plan: &[PlannedCopy], confirmed: &[String]) -> Result<(), String> {
    if collisions(root, plan)? != confirmed {
        return Err(String::from(
            "Could not import — the files in protos changed after you confirmed; nothing was copied",
        ));
    }
    for copy in plan {
        let bytes = std::fs::read(&copy.source)
            .map_err(|error| format!("Could not read {} — {error}", copy.source.display()))?;
        workspace_store::write_workspace_file(root, Path::new(&copy.destination), &bytes).map_err(
            |error| {
                format!(
                    "Could not copy {} — {}",
                    copy.destination,
                    store_error(error)
                )
            },
        )?;
    }
    Ok(())
}

impl GrpcEditor {
    /// "Import .proto files": ask for the files, then [`Self::import_chosen`].
    pub fn import_proto_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(SharedString::new_static("Import .proto files")),
        });
        let window_handle = window.window_handle();
        self.proto_import.task = Some(cx.spawn_in(window, async move |this, cx| {
            let chosen = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let message = format!("Could not open the file dialog — {error}");
                    if cx
                        .update(|_window, cx| {
                            show_toast(window_handle, message, Severity::Error, cx)
                        })
                        .is_err()
                    {
                        // The window closed while the dialog failed: nowhere to show it.
                    }
                    return;
                }
                Err(_canceled) => return,
            };
            if this
                .update_in(cx, |editor, window, cx| {
                    editor.import_chosen(chosen, window, cx)
                })
                .is_err()
            {
                // The tab closed while the dialog was open.
            }
        }));
    }

    /// Copy `chosen` into the workspace's `protos/`, asking first when that would
    /// overwrite a different file, then load the request's definitions from there.
    pub fn import_chosen(
        &mut self,
        chosen: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let window_handle = window.window_handle();
        let Some(root) = self.workspace_root.clone() else {
            show_toast(
                window_handle,
                "Open a workspace folder to import .proto files into",
                Severity::Error,
                cx,
            );
            return;
        };
        let plan = match plan_import(&chosen) {
            Ok(plan) if plan.is_empty() => return,
            Ok(plan) => plan,
            Err(message) => {
                show_toast(window_handle, message, Severity::Error, cx);
                return;
            }
        };
        self.proto_import.task = Some(cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn({
                    let root = root.clone();
                    let plan = plan.clone();
                    async move { collisions(&root, &plan) }
                })
                .await;
            let result = this.update_in(cx, |editor, window, cx| match found {
                Err(message) => show_toast(window_handle, message, Severity::Error, cx),
                Ok(found) if found.is_empty() => {
                    editor.copy_and_load(root, plan, Vec::new(), window, cx)
                }
                Ok(found) => {
                    let pending = PendingImport {
                        editor: cx.weak_entity(),
                        root,
                        plan,
                        collisions: found,
                    };
                    open_confirm(pending, window, cx);
                }
            });
            if result.is_err() {
                // The tab closed while the files were compared.
            }
        }));
    }

    /// Copy `plan` under `root` on a background task, then switch to the copies.
    fn copy_and_load(
        &mut self,
        root: PathBuf,
        plan: Vec<PlannedCopy>,
        confirmed: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let window_handle = window.window_handle();
        self.proto_import.task = Some(cx.spawn(async move |this, cx| {
            let copied = cx
                .background_spawn({
                    let plan = plan.clone();
                    async move { copy_all(&root, &plan, &confirmed) }
                })
                .await;
            let result = this.update(cx, |editor, cx| {
                editor.proto_import.task = None;
                match copied {
                    Ok(()) => editor.use_imported(&plan, cx),
                    Err(message) => show_toast(window_handle, message, Severity::Error, cx),
                }
            });
            if result.is_err() {
                // The tab closed while the files were copied; the copies stay.
            }
        }));
    }

    /// Load the definitions from the imported files.
    fn use_imported(&mut self, plan: &[PlannedCopy], cx: &mut Context<Self>) {
        let imported = plan.iter().map(|copy| copy.destination.clone());
        self.draft.descriptor_source = merged_source(&self.draft.descriptor_source, imported);
        self.source_bar
            .update(cx, |bar, cx| bar.set_selected(PROTO_SOURCE_INDEX, cx));
        let text = source_path_text(&self.draft.descriptor_source);
        self.source_path_input
            .update(cx, |input, cx| input.set_text(&text, cx));
        self.draft_edited(cx);
        self.start_load(None, cx);
    }
}

/// `current` with the `imported` files added. A request already on `.proto` files keeps
/// them and their import paths (none means each file's folder, which covers `protos/`);
/// any other source becomes the imported files with `protos` as the import path.
fn merged_source(
    current: &DescriptorSource,
    imported: impl IntoIterator<Item = String>,
) -> DescriptorSource {
    let (mut files, mut import_paths, extra) = match current {
        DescriptorSource::ProtoFiles {
            files,
            import_paths,
            extra,
        } if !files.is_empty() => (files.clone(), import_paths.clone(), extra.clone()),
        _ => (Vec::new(), Vec::new(), BTreeMap::new()),
    };
    if (files.is_empty() || !import_paths.is_empty())
        && !import_paths.iter().any(|path| path == PROTOS_DIR)
    {
        import_paths.push(String::from(PROTOS_DIR));
    }
    for file in imported {
        if !files.contains(&file) {
            files.push(file);
        }
    }
    DescriptorSource::ProtoFiles {
        files,
        import_paths,
        extra,
    }
}

/// An import waiting for the user to allow overwriting `collisions`.
struct PendingImport {
    editor: WeakEntity<GrpcEditor>,
    root: PathBuf,
    plan: Vec<PlannedCopy>,
    collisions: Vec<String>,
}

fn open_confirm(pending: PendingImport, window: &mut Window, cx: &mut App) {
    let Some(workspace) = window.root::<Workspace>().flatten() else {
        let message = format!(
            "Could not import — {} already exists and there is no window to confirm in",
            pending.collisions.join(", ")
        );
        show_toast(window.window_handle(), message, Severity::Error, cx);
        return;
    };
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_modal(window, cx, |_window, cx| ProtoImportConfirm {
            pending: Some(pending),
            cancel_focus: cx.focus_handle(),
        });
    });
}

/// The overwrite confirm (module docs).
pub struct ProtoImportConfirm {
    /// Taken by the one answer that runs.
    pending: Option<PendingImport>,
    /// The modal's focus lands on Cancel, so Enter cancels; Overwrite takes a click or
    /// Tab then Enter.
    cancel_focus: FocusHandle,
}

impl ProtoImportConfirm {
    /// The files that would be overwritten.
    pub fn collisions(&self) -> &[String] {
        self.pending
            .as_ref()
            .map_or(&[], |pending| pending.collisions.as_slice())
    }

    /// Cancel: copy nothing.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        cx.emit(DismissEvent);
    }

    /// Overwrite: dismiss, then copy every file.
    pub fn overwrite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        cx.emit(DismissEvent);
        window.defer(cx, move |window, cx| {
            let PendingImport {
                editor,
                root,
                plan,
                collisions,
            } = pending;
            if editor
                .update(cx, |editor, cx| {
                    editor.copy_and_load(root, plan, collisions, window, cx)
                })
                .is_err()
            {
                // The tab closed while the confirm was open: nothing to import into.
            }
        });
    }

    fn message(&self) -> String {
        let collisions = self.collisions();
        let mut names = collisions
            .iter()
            .take(LISTED_COLLISIONS)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if collisions.len() > LISTED_COLLISIONS {
            names.push_str(&format!(
                " and {} more",
                collisions.len() - LISTED_COLLISIONS
            ));
        }
        format!("{names} already exist with other content. Overwrite them with the chosen files?")
    }
}

impl Render for ProtoImportConfirm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(SharedString::new_static(PROTO_IMPORT_CONFIRM_SELECTOR))
            .debug_selector(|| PROTO_IMPORT_CONFIRM_SELECTOR.to_owned())
            .child(
                Modal::new(SharedString::new_static("Overwrite .proto files?"))
                    .content(v_flex().min_w_0().child(
                        Label::new(SharedString::from(self.message())).size(LabelSize::Small),
                    ))
                    .footer(
                        h_flex()
                            .justify_end()
                            .gap(DynamicSpacing::Base04.rems(cx))
                            .child(
                                Button::new(
                                    "grpc-proto-import-cancel",
                                    SharedString::new_static("Cancel"),
                                )
                                .style(ButtonStyle::Subtle)
                                .focus_handle(self.cancel_focus.clone())
                                .on_click(cx.listener(|this, _event, _window, cx| this.cancel(cx))),
                            )
                            .child(
                                Button::new(
                                    "grpc-proto-import-overwrite",
                                    SharedString::new_static("Overwrite"),
                                )
                                .style(ButtonStyle::Filled)
                                .on_click(cx.listener(
                                    |this, _event, window, cx| this.overwrite(window, cx),
                                )),
                            ),
                    ),
            )
    }
}

impl Focusable for ProtoImportConfirm {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.cancel_focus.clone()
    }
}

impl EventEmitter<DismissEvent> for ProtoImportConfirm {}

impl ModalView for ProtoImportConfirm {}

#[cfg(test)]
#[path = "proto_import_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "proto_import_merge_tests.rs"]
mod merge_tests;
