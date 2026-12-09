use std::path::PathBuf;
use std::time::Duration;

use api_model::{Auth, GrpcRequest, ItemId, NetworkSettings, SessionEvent};

use super::*;
use crate::descriptors::{DescriptorSource, load};
use crate::test_server::{Reflection, TestServer};

#[tokio::test]
async fn test_a_stream_connected_event_carries_no_http_status() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let pool = load(&DescriptorSource::ProtoFiles {
        files: vec![fixtures.join("protos/streaming.proto")],
        import_paths: vec![fixtures.join("protos"), fixtures.join("include")],
    })
    .expect("the fixture protos compile");
    let server = TestServer::start(Reflection::Off).await.expect("server");
    let request = GrpcRequest {
        id: ItemId::new(),
        name: "stream".into(),
        target: server.address().to_string(),
        service: "streaming.Echo".into(),
        method: "ServerStream".into(),
        message: r#"{"payload":"p"}"#.into(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: false,
        descriptor_source: Default::default(),
        extra: Default::default(),
    };
    let (_handle, mut events) =
        start_stream(&request, &pool, &NetworkSettings::default(), None).expect("starts");

    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), events.next())
            .await
            .expect("an event within 10s")
            .expect("Connected arrives before the stream ends");
        if let SessionEvent::Connected { details } = event {
            assert_eq!(details.response_status, None);
            return;
        }
    }
}
