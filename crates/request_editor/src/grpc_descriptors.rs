//! Where the gRPC editor's service definitions come from: server reflection, `.proto`
//! files or a descriptor set, loaded on a background task after typing settles.
//!
//! - Reflection dials through `grpc_client`'s connector, as Invoke does: the same proxy,
//!   CA bundle, client certificate and TLS-verification rules, and the request's
//!   metadata and auth on the reflection stream.
//! - A new load clears the old definitions first, so a call can never go out with a
//!   method table that describes another server or file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use api_model::{DescriptorSource, GrpcRequest, NetworkSettings};
use gpui::{AppContext as _, Context};
use gpui_tokio::Tokio;
use grpc_client::descriptors;
use grpc_client::grpc_channel::Timeouts;
use grpc_client::reflection::{ReflectionError, load_for_request_within};
use grpc_client::unary::target_url;
use prost_reflect::{DescriptorPool, MessageDescriptor};
use variables::ScopeStack;

use super::{GrpcEditor, is_tls_handshake_failure, resolve_grpc, tls_handshake_error};
use crate::SecretSources;

/// The Schema row's sources, in order.
pub(super) const REFLECTION_SOURCE_INDEX: usize = 0;
pub(super) const PROTO_SOURCE_INDEX: usize = 1;
pub(super) const DESCRIPTOR_SET_SOURCE_INDEX: usize = 2;

/// What the schema row says after Cancel stopped a load.
pub(super) const LOAD_CANCELLED: &str = "Loading the service definitions was cancelled.";

/// How long typing in the target or a path settles before descriptors reload.
pub(super) const RELOAD_DELAY: Duration = Duration::from_millis(400);

/// Where the service definitions stand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Descriptors {
    /// Nothing to load from yet (no target, no files).
    Idle,
    Loading,
    Loaded,
    /// The load failed with this message, shown as it is.
    Failed(String),
}

/// The Schema row index of `source`.
pub(super) fn source_index(source: &DescriptorSource) -> usize {
    match source {
        DescriptorSource::Reflection { .. } => REFLECTION_SOURCE_INDEX,
        DescriptorSource::ProtoFiles { .. } => PROTO_SOURCE_INDEX,
        DescriptorSource::DescriptorSet { .. } => DESCRIPTOR_SET_SOURCE_INDEX,
    }
}

/// The text the path field shows for `source`.
pub(super) fn source_path_text(source: &DescriptorSource) -> String {
    match source {
        DescriptorSource::Reflection { .. } => String::new(),
        DescriptorSource::ProtoFiles { files, .. } => files.join(", "),
        DescriptorSource::DescriptorSet { path, .. } => path.clone(),
    }
}

/// `path` as written, or under `root` when it is relative and there is one. A relative
/// path that climbs out with `..` is refused: workspace files are untrusted, and a
/// relative path means "in the workspace".
///
/// `Decision:` an absolute path is read as written when typed in the tab; one read from a
/// workspace file must first resolve inside the workspace ([`confine`]).
fn resolve_path(path: &str, root: Option<&Path>) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if path.is_relative()
        && path
            .components()
            .any(|component| component == std::path::Component::ParentDir)
    {
        return Err(format!(
            "{} leaves the workspace with \"..\" — use a path inside the workspace, or an \
             absolute path",
            path.display()
        ));
    }
    Ok(match root {
        Some(root) if path.is_relative() => root.join(path),
        _ => path,
    })
}

/// The file source `grpc_client` loads, with relative paths under `root`. `.proto`
/// files with no import paths import from their own folders (and `root`).
fn file_source(
    source: &DescriptorSource,
    root: Option<&Path>,
) -> Result<Option<descriptors::DescriptorSource>, String> {
    match source {
        DescriptorSource::Reflection { .. } => Ok(None),
        DescriptorSource::ProtoFiles {
            files,
            import_paths,
            ..
        } => {
            if files.is_empty() {
                return Err(String::from(
                    "Add the .proto files to load, e.g. protos/service.proto",
                ));
            }
            let files = files
                .iter()
                .map(|file| resolve_path(file, root))
                .collect::<Result<Vec<PathBuf>, String>>()?;
            let mut import_paths = import_paths
                .iter()
                .map(|path| resolve_path(path, root))
                .collect::<Result<Vec<PathBuf>, String>>()?;
            if import_paths.is_empty() {
                for parent in files.iter().filter_map(|file| file.parent()) {
                    if !import_paths.iter().any(|path| path == parent) {
                        import_paths.push(parent.to_path_buf());
                    }
                }
                if let Some(root) = root
                    && !import_paths.iter().any(|path| path == root)
                {
                    import_paths.push(root.to_path_buf());
                }
            }
            Ok(Some(descriptors::DescriptorSource::ProtoFiles {
                files,
                import_paths,
            }))
        }
        DescriptorSource::DescriptorSet { path, .. } => {
            if path.trim().is_empty() {
                return Err(String::from(
                    "Enter the path of a descriptor set file, e.g. protos/service.binpb",
                ));
            }
            Ok(Some(descriptors::DescriptorSource::DescriptorSet {
                path: resolve_path(path.trim(), root)?,
            }))
        }
    }
}

/// Refuse a path of `source` that resolves outside `root` once symlinks are followed:
/// a workspace file is untrusted, and its paths must not read the rest of the disk. A
/// path that does not exist is left for the load to report. File IO: background only.
pub(super) fn confine(source: &descriptors::DescriptorSource, root: &Path) -> Result<(), String> {
    let root = std::fs::canonicalize(root).map_err(|error| {
        format!(
            "Couldn't resolve the workspace folder {}: {error}",
            root.display()
        )
    })?;
    let paths: Vec<&PathBuf> = match source {
        descriptors::DescriptorSource::ProtoFiles {
            files,
            import_paths,
        } => files.iter().chain(import_paths).collect(),
        descriptors::DescriptorSource::DescriptorSet { path } => vec![path],
    };
    for path in paths {
        if let Ok(resolved) = std::fs::canonicalize(path)
            && !resolved.starts_with(&root)
        {
            return Err(format!(
                "{} is outside the workspace. Edit the path to load it from there.",
                path.display()
            ));
        }
    }
    Ok(())
}

/// The input message type of `service/method` in `pool`.
pub(super) fn input_descriptor(
    pool: &DescriptorPool,
    service: &str,
    method: &str,
) -> Option<MessageDescriptor> {
    pool.get_service_by_name(service)?
        .methods()
        .find(|candidate| candidate.name() == method)
        .map(|candidate| candidate.input())
}

/// What a load reads: files on the background executor, or the server over the network.
enum Load {
    Files {
        source: descriptors::DescriptorSource,
        /// The workspace the paths must stay inside, for paths read from its file.
        confine_to: Option<PathBuf>,
    },
    Reflection {
        request: Box<GrpcRequest>,
        network: NetworkSettings,
        scopes: Arc<ScopeStack>,
        sources: SecretSources,
        timeouts: Timeouts,
    },
}

/// Why a load failed, and whether the failure was a TLS handshake against a bare
/// `host:port` (the error then offers "Retry without TLS").
type LoadFailure = (String, bool);

/// Reflection against `request` with its `{{variables}}` and secrets resolved first.
/// Must run on a tokio runtime.
async fn reflect(
    request: &GrpcRequest,
    network: &NetworkSettings,
    scopes: &ScopeStack,
    sources: &SecretSources,
    timeouts: Timeouts,
) -> Result<DescriptorPool, LoadFailure> {
    let resolved = resolve_grpc(request, scopes, sources)
        .map_err(|error| (format!("{} {}", error.message, error.fix), false))?;
    let resolved = resolved.request;
    target_url(&resolved).map_err(|error| (error.to_string(), false))?;
    load_for_request_within(&resolved, network, Some(sources.store.clone()), timeouts)
        .await
        .map_err(|error| match &error {
            ReflectionError::Call(call) if is_tls_handshake_failure(&resolved, call) => {
                let error = tls_handshake_error(&resolved.target);
                (format!("{} {}", error.message, error.fix), true)
            }
            _ => (error.to_string(), false),
        })
}

impl GrpcEditor {
    /// Load the service definitions from the current source now.
    pub fn load_descriptors(&mut self, cx: &mut Context<Self>) {
        self.start_load(None, cx);
    }

    /// Start a descriptor load, after `delay` when typing may still be going on. It
    /// replaces any load in flight; nothing is read or dialed until the delay is over.
    pub(super) fn start_load(&mut self, delay: Option<Duration>, cx: &mut Context<Self>) {
        self.pending_load = None;
        self.offers_plaintext = false;
        self.clear_definitions(cx);
        let source = match file_source(
            &self.draft.descriptor_source,
            self.workspace_root.as_deref(),
        ) {
            Ok(source) => source,
            Err(message) => {
                self.finish_load(Err(message), cx);
                return;
            }
        };
        let load = match source {
            Some(source) => Load::Files {
                source,
                confine_to: (!self.paths_confirmed)
                    .then(|| self.workspace_root.clone())
                    .flatten(),
            },
            None => {
                if self.draft.target.trim().is_empty() {
                    self.descriptors = Descriptors::Idle;
                    cx.notify();
                    return;
                }
                // A `{{variable}}` target is checked once it is resolved.
                if !self.draft.target.contains("{{")
                    && let Err(error) = target_url(&self.draft)
                {
                    self.finish_load(Err(error.to_string()), cx);
                    return;
                }
                Load::Reflection {
                    request: Box::new(self.draft.clone()),
                    network: settings::network_settings(cx),
                    scopes: self.scopes.clone(),
                    sources: self.secret_sources.clone(),
                    timeouts: self.reflection_timeouts(cx),
                }
            }
        };
        self.descriptors = Descriptors::Loading;
        cx.notify();
        self.pending_load = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = delay {
                cx.background_executor().timer(delay).await;
            }
            let result = match load {
                Load::Files { source, confine_to } => {
                    cx.background_spawn(async move {
                        if let Some(root) = confine_to {
                            confine(&source, &root).map_err(|message| (message, false))?;
                        }
                        descriptors::load(&source).map_err(|error| (error.to_string(), false))
                    })
                    .await
                }
                Load::Reflection {
                    request,
                    network,
                    scopes,
                    sources,
                    timeouts,
                } => {
                    let reflection = Tokio::spawn(cx, async move {
                        reflect(&request, &network, &scopes, &sources, timeouts).await
                    });
                    match reflection.await {
                        Ok(result) => result,
                        Err(_) => Err((String::from("The reflection request was stopped."), false)),
                    }
                }
            };
            if this
                .update(cx, |editor, cx| {
                    editor.pending_load = None;
                    let result = result.map_err(|(message, plaintext)| {
                        editor.offers_plaintext = plaintext;
                        message
                    });
                    editor.finish_load(result, cx);
                })
                .is_err()
            {
                // The tab closed while the descriptors loaded.
            }
        }));
    }

    /// Stop the load in flight; dropping its task stops the dial or the reflection
    /// stream. The schema row then offers Retry.
    pub fn cancel_load(&mut self, cx: &mut Context<Self>) {
        if self.pending_load.take().is_none() {
            return;
        }
        self.offers_plaintext = false;
        self.finish_load(Err(String::from(LOAD_CANCELLED)), cx);
    }

    /// Use `timeouts` for reflection loads instead of the defaults and the
    /// `request.timeout_ms` setting.
    pub fn set_reflection_timeouts(&mut self, timeouts: Timeouts) {
        self.reflection_timeouts = Some(timeouts);
    }

    /// The connect and per-answer defaults, with the whole load bounded by the
    /// `request.timeout_ms` setting.
    fn reflection_timeouts(&self, cx: &Context<Self>) -> Timeouts {
        self.reflection_timeouts.unwrap_or_else(|| Timeouts {
            reflection: settings::request_timeout(cx),
            ..Timeouts::default()
        })
    }

    /// Forget the loaded definitions and refresh what shows them.
    fn clear_definitions(&mut self, cx: &mut Context<Self>) {
        self.pool = None;
        self.methods.clear();
        self.refresh_picker(cx);
        self.validate_message();
        self.refresh_definition();
        cx.notify();
    }

    fn finish_load(&mut self, result: Result<DescriptorPool, String>, cx: &mut Context<Self>) {
        match result {
            Ok(pool) => {
                self.methods = descriptors::methods(&pool);
                self.pool = Some(pool);
                self.descriptors = Descriptors::Loaded;
            }
            Err(message) => {
                self.methods.clear();
                self.pool = None;
                self.descriptors = Descriptors::Failed(message);
            }
        }
        self.refresh_picker(cx);
        self.validate_message();
        self.refresh_definition();
        cx.notify();
    }
}

#[cfg(test)]
#[path = "grpc_descriptors_confine_tests.rs"]
mod confine_tests;

#[cfg(test)]
#[path = "grpc_descriptors_outside_tests.rs"]
mod outside_tests;
