use tonic::transport::Channel;

use super::*;
use crate::descriptors::{MethodInfo, MethodKind, methods};
use crate::test_server::{Reflection, TestServer};

async fn connect(server: &TestServer) -> Channel {
    Channel::from_shared(server.url())
        .expect("a valid endpoint")
        .connect()
        .await
        .expect("the test server accepts connections")
}

fn say_hello() -> MethodInfo {
    MethodInfo {
        service: "helloworld.Greeter".into(),
        method: "SayHello".into(),
        kind: MethodKind::Unary,
        input: "helloworld.HelloRequest".into(),
        output: "helloworld.HelloReply".into(),
    }
}

#[tokio::test]
async fn reflection_v1_lists_greeter() {
    let server = TestServer::start(Reflection::V1)
        .await
        .expect("server starts");
    let pool = load(connect(&server).await)
        .await
        .expect("reflection loads");

    let methods = methods(&pool);
    assert!(methods.contains(&say_hello()), "{methods:?}");
    assert!(
        methods
            .iter()
            .any(|method| method.service == "streaming.Echo" && method.kind == MethodKind::Bidi)
    );
    // The import arrived transitively.
    assert!(pool.get_message_by_name("common.Ping").is_some());
    assert!(
        !methods
            .iter()
            .any(|method| method.service.starts_with("grpc.reflection.")),
        "the reflection service itself is not a user method"
    );
}

#[tokio::test]
async fn falls_back_to_v1alpha() {
    let server = TestServer::start(Reflection::V1Alpha)
        .await
        .expect("server starts");
    let pool = load(connect(&server).await).await.expect("v1alpha loads");

    assert!(methods(&pool).contains(&say_hello()));
}

#[tokio::test]
async fn no_reflection_reports_exact_message() {
    let server = TestServer::start(Reflection::Off)
        .await
        .expect("server starts");
    let error = load(connect(&server).await)
        .await
        .expect_err("no reflection service");

    assert!(matches!(error, DescriptorError::ReflectionUnavailable));
    assert_eq!(
        error.to_string(),
        "Server reflection not available — import .proto files"
    );
}
