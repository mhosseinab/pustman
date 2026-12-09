//! A second import adds to the request's `.proto` list instead of replacing it.

use std::collections::BTreeMap;

use api_model::DescriptorSource;

use super::merged_source;

fn proto_files(files: &[&str], import_paths: &[&str]) -> DescriptorSource {
    DescriptorSource::ProtoFiles {
        files: files.iter().map(|file| file.to_string()).collect(),
        import_paths: import_paths.iter().map(|path| path.to_string()).collect(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn test_an_import_keeps_the_files_already_listed() {
    let merged = merged_source(
        &proto_files(&["protos/greeter.proto"], &["protos"]),
        [
            String::from("protos/greeter.proto"),
            String::from("protos/billing.proto"),
        ],
    );
    assert_eq!(
        merged,
        proto_files(
            &["protos/greeter.proto", "protos/billing.proto"],
            &["protos"]
        )
    );
}

#[test]
fn test_an_import_onto_reflection_uses_the_imported_files_and_protos() {
    let merged = merged_source(
        &DescriptorSource::default(),
        [String::from("protos/greeter.proto")],
    );
    assert_eq!(merged, proto_files(&["protos/greeter.proto"], &["protos"]));
}

#[test]
fn test_files_resolving_from_their_own_folders_keep_doing_so() {
    let merged = merged_source(
        &proto_files(&["api/service.proto"], &[]),
        [String::from("protos/greeter.proto")],
    );
    assert_eq!(
        merged,
        proto_files(&["api/service.proto", "protos/greeter.proto"], &[])
    );
}
