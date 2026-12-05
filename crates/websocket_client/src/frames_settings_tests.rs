use std::collections::BTreeMap;

use api_model::{Auth, ItemId, WebSocketRequest};
use http_engine::SendSettings;

use super::{CloseInitiator, Composer, FrameEvent, FrameSession, compose};
use crate::connect::ConnectNetwork;
use crate::connection_settings::{WebSocketSettings, connect_with_settings};
use crate::test_echo_server::TestEchoServer;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

#[test]
fn test_settings_session_reports_the_oversized_message_error_and_the_close() {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("server");
    let request = WebSocketRequest {
        id: ItemId::new(),
        name: "frames".to_string(),
        url: server.url("/"),
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    };
    let network = ConnectNetwork {
        settings: SendSettings::default(),
        secret_store: None,
        runtime: runtime.handle().clone(),
    };
    let settings = WebSocketSettings {
        max_message_size: Some(4),
        ..WebSocketSettings::default()
    };
    let (handle, stream) =
        connect_with_settings(&request, &[], network, settings).expect("connect");
    let mut session = FrameSession::from_settings_session(handle, stream);
    let events = runtime.block_on(async {
        let mut events = Vec::new();
        while let Some(event) = session.next().await {
            if matches!(event, FrameEvent::Connected { .. }) {
                session.send(compose(&Composer::Text("too long".to_string())).expect("compose"));
            }
            events.push(event);
        }
        events
    });
    assert!(
        events.iter().any(|event| matches!(
            event,
            FrameEvent::Error(error) if error.message.starts_with("Message too large")
        )),
        "{events:?}"
    );
    assert!(
        matches!(
            events.last(),
            Some(FrameEvent::Closed {
                initiator: CloseInitiator::Client,
                ..
            })
        ),
        "{events:?}"
    );
}
