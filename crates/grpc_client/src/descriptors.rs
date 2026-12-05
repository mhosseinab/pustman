//! Service descriptors compiled at runtime (REQ-GRPC-01/02): `.proto` files through
//! protox with import paths, or a serialized `FileDescriptorSet`. No protoc.

use std::path::PathBuf;

use prost_reflect::DescriptorPool;

/// Where a request's service definitions come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DescriptorSource {
    /// `.proto` files; imports resolve against `import_paths`, in order.
    ProtoFiles {
        files: Vec<PathBuf>,
        import_paths: Vec<PathBuf>,
    },
    /// A binary `FileDescriptorSet` (e.g. `protoc --include_imports -o set.binpb`).
    DescriptorSet { path: PathBuf },
}

#[derive(Debug, thiserror::Error)]
pub enum DescriptorError {
    /// protox's debug form is `file:line:column: message`, the location the user needs
    /// to fix the proto; its display form drops the location.
    #[error("could not compile the .proto files: {location_message}")]
    Compile { location_message: String },
    #[error("could not read the descriptor set {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{} is not a valid FileDescriptorSet: {source}", path.display())]
    InvalidDescriptorSet {
        path: PathBuf,
        source: prost_reflect::DescriptorError,
    },
    /// Neither `grpc.reflection.v1` nor `v1alpha` is served.
    #[error("Server reflection not available — import .proto files")]
    ReflectionUnavailable,
    #[error("server reflection failed: {message}")]
    Reflection { message: String },
}

impl From<protox::Error> for DescriptorError {
    fn from(error: protox::Error) -> Self {
        DescriptorError::Compile {
            location_message: format!("{error:?}"),
        }
    }
}

/// Builds a descriptor pool from `source`. Reads files synchronously: call it off the
/// foreground thread.
pub fn load(source: &DescriptorSource) -> Result<DescriptorPool, DescriptorError> {
    match source {
        DescriptorSource::ProtoFiles {
            files,
            import_paths,
        } => {
            let mut compiler = protox::Compiler::new(import_paths)?;
            compiler.include_imports(true);
            compiler.open_files(files)?;
            Ok(compiler.descriptor_pool())
        }
        DescriptorSource::DescriptorSet { path } => {
            let bytes = std::fs::read(path).map_err(|source| DescriptorError::Read {
                path: path.clone(),
                source,
            })?;
            DescriptorPool::decode(bytes.as_slice()).map_err(|source| {
                DescriptorError::InvalidDescriptorSet {
                    path: path.clone(),
                    source,
                }
            })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    Unary,
    ServerStreaming,
    ClientStreaming,
    Bidi,
}

/// One callable method; names are fully qualified (`package.Service`, `package.Message`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodInfo {
    pub service: String,
    pub method: String,
    pub kind: MethodKind,
    pub input: String,
    pub output: String,
}

/// Every method in `pool`, sorted by service then method.
pub fn methods(pool: &DescriptorPool) -> Vec<MethodInfo> {
    let mut methods: Vec<MethodInfo> = pool
        .services()
        .flat_map(|service| service.methods().collect::<Vec<_>>())
        .map(|method| MethodInfo {
            service: method.parent_service().full_name().to_string(),
            method: method.name().to_string(),
            kind: match (method.is_client_streaming(), method.is_server_streaming()) {
                (false, false) => MethodKind::Unary,
                (false, true) => MethodKind::ServerStreaming,
                (true, false) => MethodKind::ClientStreaming,
                (true, true) => MethodKind::Bidi,
            },
            input: method.input().full_name().to_string(),
            output: method.output().full_name().to_string(),
        })
        .collect();
    methods
        .sort_by(|left, right| (&left.service, &left.method).cmp(&(&right.service, &right.method)));
    methods
}

#[cfg(test)]
#[path = "descriptors_tests.rs"]
mod tests;
