//! Resolving body file references against the workspace root (REQ-HTTP-05).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui::{App, Global};

use crate::error::TransportError;
use crate::request::{MultipartValue, RequestBody};

/// The body file references the user confirmed this session: picked through the file
/// dialog, or allowed from the "outside the workspace" confirm.
///
/// `Decision:` a reference that can leave the workspace — absolute, rooted or climbing
/// with `..` — is read only once the user confirmed it. Imported collections and
/// pulled workspace files are untrusted, and a stored path cannot say whether a person
/// picked it or a file planted it, so the confirmation lives here, in memory, keyed by
/// the exact reference: a file the user picks is confirmed by the pick, and any other
/// is asked about once per session. A plain relative reference stays inside the
/// workspace root ([`resolve_file_ref`]) and needs no confirmation.
#[derive(Default)]
pub struct ConfirmedBodyFiles(BTreeSet<PathBuf>);

impl Global for ConfirmedBodyFiles {}

impl ConfirmedBodyFiles {
    /// Confirm `reference` for every later send in this session.
    pub fn confirm(reference: impl Into<PathBuf>, cx: &mut App) {
        cx.default_global::<Self>().0.insert(reference.into());
    }

    /// The confirmed references now — what one send checks against.
    pub fn snapshot(cx: &App) -> BTreeSet<PathBuf> {
        cx.try_global::<Self>()
            .map(|confirmed| confirmed.0.clone())
            .unwrap_or_default()
    }
}

/// Whether reading `reference` needs the user's confirmation first: it can point
/// outside the workspace (absolute, rooted, or with a `..` step) and was not confirmed.
pub fn needs_confirmation(reference: &Path, confirmed: &BTreeSet<PathBuf>) -> bool {
    api_model::file_reference_can_leave_workspace(reference) && !confirmed.contains(reference)
}

/// The first file of `body` that [`needs_confirmation`], as
/// [`TransportError::FileOutsideWorkspace`] — checked before anything is read.
pub fn check_body_files_confirmed(
    body: &RequestBody,
    confirmed: &BTreeSet<PathBuf>,
) -> Result<(), TransportError> {
    let unconfirmed = match body {
        RequestBody::File(path) => needs_confirmation(path, confirmed).then_some(path),
        RequestBody::Multipart(fields) => fields.iter().find_map(|field| match &field.value {
            MultipartValue::File(path) => needs_confirmation(path, confirmed).then_some(path),
            _ => None,
        }),
        _ => None,
    };
    match unconfirmed {
        Some(path) => Err(TransportError::FileOutsideWorkspace {
            path: path.to_string_lossy().into_owned(),
        }),
        None => Ok(()),
    }
}

/// Resolve a body file reference to a concrete path (REQ-HTTP-05).
///
/// A relative reference is joined onto `workspace_root` and must stay inside it: the
/// joined path and the root are canonicalized, and a resolved path outside the root is
/// refused with [`TransportError::Io`]. Imported collections are untrusted data, so a
/// relative reference must not read arbitrary local files via `..` or symlinks. An
/// absolute reference is kept as is ([`resolve_absolute_file_ref`]), because paths
/// outside the workspace are stored absolute. If the file does not exist, the send fails
/// with [`TransportError::FileNotFound`] naming that path; an empty reference, or one
/// that names a folder or anything else that is not a file, is refused up front.
///
/// The filesystem calls are blocking: callers run this on a background task, never on
/// the GPUI foreground thread.
pub fn resolve_file_ref(workspace_root: &Path, reference: &str) -> Result<PathBuf, TransportError> {
    if reference.trim().is_empty() {
        return Err(TransportError::Io {
            detail: "The body has no file selected.".to_string(),
        });
    }
    if Path::new(reference).is_absolute() {
        return resolve_absolute_file_ref(Path::new(reference));
    }

    let path = workspace_root.join(reference);
    let canonical_path = std::fs::canonicalize(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            TransportError::FileNotFound {
                path: path.to_string_lossy().into_owned(),
            }
        } else {
            io_detail("the body file", &error)
        }
    })?;
    let canonical_root = std::fs::canonicalize(workspace_root)
        .map_err(|error| io_detail("the workspace root", &error))?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(TransportError::Io {
            detail: "The body file reference resolves outside the workspace root; \
                     files outside the workspace must use an absolute path."
                .to_string(),
        });
    }
    require_file(&canonical_path, &path)?;
    Ok(path)
}

/// An absolute body file reference, checked the way [`resolve_file_ref`] checks one:
/// it must name a file that exists. `metadata` rather than `Path::exists`, which reads
/// a file it may not open as missing.
fn resolve_absolute_file_ref(path: &Path) -> Result<PathBuf, TransportError> {
    require_file(path, path)?;
    Ok(path.to_path_buf())
}

/// `path` names a regular file (symlinks followed); `shown` is what a missing file's
/// error names.
fn require_file(path: &Path, shown: &Path) -> Result<(), TransportError> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(TransportError::Io {
            detail: "The body file reference names a folder or another non-file; \
                     pick a file."
                .to_string(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(TransportError::FileNotFound {
                path: shown.to_string_lossy().into_owned(),
            })
        }
        Err(error) => Err(io_detail("the body file", &error)),
    }
}

/// `detail` is path-free and reference-free: [`TransportError`]'s `Debug` prints it
/// verbatim into logs (PRD §7), and `std::io::Error`'s `Display` can embed the path,
/// so only the error kind reaches the detail.
fn io_detail(subject: &str, error: &std::io::Error) -> TransportError {
    TransportError::Io {
        detail: format!("Could not access {subject}: {}", error.kind()),
    }
}

#[cfg(test)]
#[path = "file_ref_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "file_ref_confirm_tests.rs"]
mod confirm_tests;

#[cfg(test)]
#[path = "file_ref_outside_root_tests.rs"]
mod outside_root_tests;

#[cfg(test)]
#[path = "file_ref_target_tests.rs"]
mod target_tests;
