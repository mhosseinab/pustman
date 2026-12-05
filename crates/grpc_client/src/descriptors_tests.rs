use std::path::PathBuf;

use super::*;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn import_paths() -> Vec<PathBuf> {
    vec![fixtures().join("protos"), fixtures().join("include")]
}

fn streaming_source() -> DescriptorSource {
    DescriptorSource::ProtoFiles {
        files: vec![fixtures().join("protos/streaming.proto")],
        import_paths: import_paths(),
    }
}

#[test]
fn compiles_protos_with_import_path() {
    let pool = load(&DescriptorSource::ProtoFiles {
        files: vec![
            fixtures().join("protos/helloworld.proto"),
            fixtures().join("protos/streaming.proto"),
        ],
        import_paths: import_paths(),
    })
    .expect("protos compile");

    assert!(pool.get_message_by_name("common.Ping").is_some());
    assert!(methods(&pool).contains(&MethodInfo {
        service: "helloworld.Greeter".into(),
        method: "SayHello".into(),
        kind: MethodKind::Unary,
        input: "helloworld.HelloRequest".into(),
        output: "helloworld.HelloReply".into(),
    }));
}

#[test]
fn lists_all_four_method_kinds() {
    let pool = load(&streaming_source()).expect("protos compile");

    let listed: Vec<(String, String, MethodKind)> = methods(&pool)
        .into_iter()
        .map(|method| (method.service, method.method, method.kind))
        .collect();
    let echo = |method: &str, kind| ("streaming.Echo".to_string(), method.to_string(), kind);
    assert_eq!(
        listed,
        vec![
            echo("Bidi", MethodKind::Bidi),
            echo("ClientStream", MethodKind::ClientStreaming),
            echo("ServerStream", MethodKind::ServerStreaming),
            echo("Unary", MethodKind::Unary),
        ]
    );
}

#[test]
fn syntax_error_names_file_and_line() {
    let error = load(&DescriptorSource::ProtoFiles {
        files: vec![fixtures().join("broken/broken.proto")],
        import_paths: vec![fixtures().join("broken")],
    })
    .expect_err("a missing semicolon fails to compile");

    let message = error.to_string();
    assert!(message.contains("broken.proto:7:"), "{message}");
}

#[test]
fn loads_descriptor_set_file() {
    let mut compiler = protox::Compiler::new(import_paths()).expect("compiler");
    compiler.include_imports(true);
    compiler
        .open_file(fixtures().join("protos/streaming.proto"))
        .expect("protos compile");
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("streaming.binpb");
    std::fs::write(&path, compiler.encode_file_descriptor_set()).expect("write set");

    let pool = load(&DescriptorSource::DescriptorSet { path }).expect("set loads");

    assert_eq!(methods(&pool).len(), 4);
    assert!(pool.get_message_by_name("common.Pong").is_some());
}
