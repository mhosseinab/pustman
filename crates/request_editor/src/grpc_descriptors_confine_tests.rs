//! Descriptor and `.proto` paths that climb out of the workspace with `..` are refused
//! before anything is read.

use std::path::Path;

use api_model::DescriptorSource;

use super::file_source;

#[test]
fn test_a_proto_path_climbing_out_of_the_workspace_is_refused() {
    let source = DescriptorSource::ProtoFiles {
        files: vec![String::from("../../outside/secret.proto")],
        import_paths: Vec::new(),
        extra: Default::default(),
    };
    let error = file_source(&source, Some(Path::new("/workspace"))).expect_err("refused");
    assert!(error.contains("leaves the workspace"), "{error}");
}

#[test]
fn test_a_descriptor_set_import_path_climbing_out_is_refused() {
    let source = DescriptorSource::ProtoFiles {
        files: vec![String::from("protos/service.proto")],
        import_paths: vec![String::from("protos/../../..")],
        extra: Default::default(),
    };
    assert!(file_source(&source, Some(Path::new("/workspace"))).is_err());
}

#[test]
fn test_a_proto_path_inside_the_workspace_resolves_under_the_root() {
    let source = DescriptorSource::ProtoFiles {
        files: vec![String::from("protos/service.proto")],
        import_paths: Vec::new(),
        extra: Default::default(),
    };
    assert!(file_source(&source, Some(Path::new("/workspace"))).is_ok());
}
