//! Paths from a workspace file must resolve inside the workspace, symlinks followed.

use grpc_client::descriptors::DescriptorSource;

use super::confine;

#[test]
fn test_an_absolute_proto_path_outside_the_workspace_is_refused() {
    let workspace = tempfile::tempdir().expect("a temp dir");
    let outside = tempfile::tempdir().expect("a temp dir");
    let file = outside.path().join("secret.proto");
    std::fs::write(&file, "syntax = \"proto3\";").expect("write");
    let source = DescriptorSource::ProtoFiles {
        files: vec![file],
        import_paths: Vec::new(),
    };
    let error = confine(&source, workspace.path()).expect_err("refused");
    assert!(error.contains("outside the workspace"), "{error}");
}

#[cfg(unix)]
#[test]
fn test_a_descriptor_set_behind_a_symlink_out_of_the_workspace_is_refused() {
    let workspace = tempfile::tempdir().expect("a temp dir");
    let outside = tempfile::tempdir().expect("a temp dir");
    std::fs::write(outside.path().join("set.binpb"), b"").expect("write");
    std::os::unix::fs::symlink(outside.path(), workspace.path().join("link")).expect("link");
    let source = DescriptorSource::DescriptorSet {
        path: workspace.path().join("link/set.binpb"),
    };
    assert!(confine(&source, workspace.path()).is_err());
}

#[test]
fn test_a_proto_path_inside_the_workspace_is_allowed() {
    let workspace = tempfile::tempdir().expect("a temp dir");
    let file = workspace.path().join("service.proto");
    std::fs::write(&file, "syntax = \"proto3\";").expect("write");
    let source = DescriptorSource::ProtoFiles {
        files: vec![file],
        import_paths: vec![workspace.path().to_path_buf()],
    };
    assert_eq!(confine(&source, workspace.path()), Ok(()));
}
