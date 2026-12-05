use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{ItemId, Payload, ProtocolFields, SessionEvent, SocketIoRequest};
use futures::StreamExt;
use http_engine::SendSettings;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use socketioxide::SocketIo;
use socketioxide::extract::{AckSender, Data, SocketRef};
use tokio::net::TcpListener;

use super::{ListenFilter, SocketIoEmitter};
use crate::connect::ConnectNetwork;
use crate::frames::Composer;
use crate::socketio::{SocketIoStream, connect_socketio};

type Recorded = Arc<Mutex<Vec<Value>>>;

/// A server on `/` that acks `ack` with its data, records `multi`, and on `trigger` emits
/// `news`, `weather` and then `done`.
fn start_server(runtime: &tokio::runtime::Runtime) -> (String, Recorded) {
    let listener = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("bind");
    let address = listener.local_addr().expect("address");
    let recorded: Recorded = Arc::default();
    let _guard = runtime.enter();
    let (service, io) = SocketIo::new_svc();
    let on_connect = {
        let recorded = recorded.clone();
        move |socket: SocketRef| {
            let recorded = recorded.clone();
            async move {
                socket.on("ack", async |Data(data): Data<Value>, ack: AckSender| {
                    ack.send(&data).expect("ack");
                });
                socket.on(
                    "multi",
                    async move |Data((first, second, third)): Data<(
                        Value,
                        Value,
                        bytes::Bytes,
                    )>| {
                        let args = Value::Array(vec![first, second, Value::from(third.to_vec())]);
                        recorded.lock().expect("lock").push(args);
                    },
                );
                socket.on("trigger", async |socket: SocketRef| {
                    for event in ["news", "weather", "done"] {
                        socket.emit(event, &event).expect("emit");
                    }
                });
            }
        }
    };
    io.ns("/", on_connect);
    runtime.spawn(async move {
        while let Ok((stream, _peer)) = listener.accept().await {
            let service = service.clone();
            tokio::spawn(async move {
                let connection = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .with_upgrades();
                connection.await.ok();
            });
        }
    });
    (format!("http://{address}"), recorded)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn request(url: String, listen: &[&str], all_events: bool) -> SocketIoRequest {
    SocketIoRequest {
        id: ItemId::new(),
        name: "socket".to_string(),
        url,
        path: "/socket.io".to_string(),
        namespace: "/".to_string(),
        headers: Vec::new(),
        auth_payload: String::new(),
        handshake_timeout_ms: Some(5_000),
        listen: listen.iter().map(|name| name.to_string()).collect(),
        all_events,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn open(
    runtime: &tokio::runtime::Runtime,
    request: &SocketIoRequest,
) -> (SocketIoEmitter, SocketIoStream) {
    let network = ConnectNetwork {
        settings: SendSettings::default(),
        secret_store: None,
        runtime: runtime.handle().clone(),
    };
    let (handle, mut stream) = connect_socketio(request, network).expect("connect");
    runtime.block_on(async {
        while let Some(event) = stream.next().await {
            if matches!(event, SessionEvent::Connected { .. }) {
                return;
            }
        }
        panic!("the session ended before connecting");
    });
    (SocketIoEmitter::new(handle), stream)
}

/// Events until `stop` matches one (inclusive).
fn collect_until(
    runtime: &tokio::runtime::Runtime,
    stream: &mut SocketIoStream,
    stop: impl Fn(&SessionEvent) -> bool,
) -> Vec<SessionEvent> {
    runtime.block_on(async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let last = stop(&event);
            events.push(event);
            if last {
                break;
            }
        }
        events
    })
}

fn row(event: &SessionEvent) -> Option<(bool, String, Option<u64>, String)> {
    let (received, message) = match event {
        SessionEvent::Sent(message) => (false, message),
        SessionEvent::Received(message) => (true, message),
        _ => return None,
    };
    let ProtocolFields::SocketIo { event, ack_id } = &message.fields else {
        return None;
    };
    let Payload::Inline(bytes) = &message.payload else {
        return None;
    };
    Some((
        received,
        event.clone(),
        *ack_id,
        String::from_utf8_lossy(bytes).into_owned(),
    ))
}

fn received_name(event: &SessionEvent) -> Option<String> {
    row(event).and_then(|(received, name, _, _)| received.then_some(name))
}

#[test]
fn emit_with_ack_links_reply() {
    let runtime = runtime();
    let (url, _recorded) = start_server(&runtime);
    let (emitter, mut stream) = open(&runtime, &request(url, &[], true));

    let ack_id = emitter
        .emit("ack", &[Composer::Json(r#"{"n": 1}"#.to_string())], true)
        .expect("emit")
        .expect("an ack id");
    let events = collect_until(&runtime, &mut stream, |event| {
        matches!(row(event), Some((true, _, Some(_), _)))
    });
    let rows: Vec<_> = events.iter().filter_map(row).collect();

    assert_eq!(
        rows.first(),
        Some(&(
            false,
            "ack".to_string(),
            Some(ack_id),
            r#"["ack",{"n":1}]"#.to_string()
        ))
    );
    assert_eq!(
        rows.last(),
        Some(&(
            true,
            String::new(),
            Some(ack_id),
            r#"[{"n":1}]"#.to_string()
        ))
    );
}

#[test]
fn multiple_args_sent_in_order() {
    let runtime = runtime();
    let (url, recorded) = start_server(&runtime);
    let (emitter, mut stream) = open(&runtime, &request(url, &[], true));

    let ack_id = emitter
        .emit(
            "multi",
            &[
                Composer::Text("first".to_string()),
                Composer::Json("[2, 3]".to_string()),
                Composer::Hex("ff00".to_string()),
            ],
            false,
        )
        .expect("emit");
    let events = collect_until(&runtime, &mut stream, |event| row(event).is_some());

    assert_eq!(ack_id, None);
    assert_eq!(
        events.iter().find_map(row),
        Some((
            false,
            "multi".to_string(),
            None,
            r#"["multi","first",[2,3],{"_placeholder":true,"num":0}]"#.to_string()
        ))
    );
    // The server sees the arguments in the order they were emitted.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let seen = loop {
        if let Some(seen) = recorded.lock().expect("lock").first().cloned() {
            break seen;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the server saw no emit"
        );
        runtime.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(10)).await });
    };
    let Value::Array(args) = seen else {
        panic!("expected the arguments as an array, got {seen:?}");
    };
    assert_eq!(args.first(), Some(&serde_json::json!("first")));
    assert_eq!(args.get(1), Some(&serde_json::json!([2, 3])));
    assert_eq!(args.get(2), Some(&serde_json::json!([255, 0])));
    assert_eq!(args.len(), 3);
}

#[test]
fn listen_list_filters_events() {
    let runtime = runtime();
    let (url, _recorded) = start_server(&runtime);
    let request = request(url, &["news", " done "], false);
    let filter = ListenFilter::from_request(&request);
    let (emitter, mut stream) = open(&runtime, &request);

    emitter.emit("trigger", &[], false).expect("emit");
    let events = collect_until(&runtime, &mut stream, |event| {
        received_name(event).as_deref() == Some("done")
    });
    let logged: Vec<_> = events
        .iter()
        .filter(|event| filter.accepts(event))
        .filter_map(received_name)
        .collect();

    assert_eq!(logged, ["news", "done"]);
    // The Sent row of the user's own emit is never filtered.
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Sent(_)) && filter.accepts(event))
    );
}

#[test]
fn all_events_mode_receives_everything() {
    let runtime = runtime();
    let (url, _recorded) = start_server(&runtime);
    let request = request(url, &["news"], true);
    let filter = ListenFilter::from_request(&request);
    let (emitter, mut stream) = open(&runtime, &request);

    emitter.emit("trigger", &[], false).expect("emit");
    let events = collect_until(&runtime, &mut stream, |event| {
        received_name(event).as_deref() == Some("done")
    });
    let logged: Vec<_> = events
        .iter()
        .filter(|event| filter.accepts(event))
        .filter_map(received_name)
        .collect();

    assert_eq!(logged, ["news", "weather", "done"]);
}
