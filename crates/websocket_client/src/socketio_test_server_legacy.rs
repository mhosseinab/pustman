//! An in-process Engine.IO 3 server (Socket.IO v2/v3 framing) on 127.0.0.1 for tests,
//! written against tungstenite because socketioxide no longer speaks Engine.IO 3:
//! - it opens with `0{…pingInterval, pingTimeout}` and, in [`LegacyOptions::auto_join_root`]
//!   mode (V2), puts the socket in `/` with an unprompted `40`;
//! - it answers CONNECT with CONNECT, except namespace `/denied`, which gets the V2
//!   `ERROR` packet `44/denied,"Not authorized"`;
//! - it answers each ping `2` with `3` unless [`LegacyOptions::answer_pings`] is off;
//! - it acknowledges every event that carries an ack id with the event's arguments, and
//!   echoes binary events (the text packet, then its attachment frames unchanged).
//!
//! It records the upgrade query and every frame it received.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use futures::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

use crate::socketio::{parse_packet, socket_packet};

#[derive(Clone, Copy, Debug)]
pub struct LegacyOptions {
    pub ping_interval_ms: u64,
    pub ping_timeout_ms: u64,
    pub answer_pings: bool,
    pub auto_join_root: bool,
}

impl Default for LegacyOptions {
    fn default() -> Self {
        Self {
            ping_interval_ms: 25_000,
            ping_timeout_ms: 5_000,
            answer_pings: true,
            auto_join_root: false,
        }
    }
}

/// One frame the server received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Received {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Default)]
struct Log {
    queries: Vec<String>,
    frames: Vec<Received>,
}

pub struct TestLegacySocketIoServer {
    address: SocketAddr,
    log: Arc<Mutex<Log>>,
}

impl TestLegacySocketIoServer {
    /// Start serving on `runtime`.
    ///
    /// # Errors
    ///
    /// When no loopback port can be bound.
    pub fn start(
        runtime: &tokio::runtime::Handle,
        options: LegacyOptions,
    ) -> std::io::Result<Self> {
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0"))?;
        let address = listener.local_addr()?;
        let log = Arc::new(Mutex::new(Log::default()));
        runtime.spawn({
            let log = log.clone();
            async move {
                while let Ok((stream, _peer)) = listener.accept().await {
                    tokio::spawn(serve(stream, options, log.clone()));
                }
            }
        });
        Ok(Self { address, log })
    }

    /// `http://127.0.0.1:<port>`.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The upgrade request query of every connection, in order.
    pub fn queries(&self) -> Vec<String> {
        self.log
            .lock()
            .map(|log| log.queries.clone())
            .unwrap_or_default()
    }

    /// Every frame received, in order.
    pub fn frames(&self) -> Vec<Received> {
        self.log
            .lock()
            .map(|log| log.frames.clone())
            .unwrap_or_default()
    }

    /// The received text frames.
    pub fn texts(&self) -> Vec<String> {
        self.frames()
            .into_iter()
            .filter_map(|frame| match frame {
                Received::Text(text) => Some(text),
                Received::Binary(_) => None,
            })
            .collect()
    }
}

/// The server's reply frames to one received text packet.
fn replies(text: &str, options: LegacyOptions) -> Vec<Frame> {
    if text == "2" {
        return if options.answer_pings {
            vec![Frame::text("3")]
        } else {
            Vec::new()
        };
    }
    let Some(packet) = text.strip_prefix('4').and_then(parse_packet) else {
        return Vec::new();
    };
    match packet.kind {
        0 if packet.namespace == "/denied" => vec![Frame::text(socket_packet(
            '4',
            packet.namespace,
            "\"Not authorized\"",
        ))],
        0 => vec![Frame::text(socket_packet('0', packet.namespace, ""))],
        2 => {
            let Some(id) = packet.ack_id else {
                return Vec::new();
            };
            let mut values =
                serde_json::from_str::<Vec<serde_json::Value>>(packet.data).unwrap_or_default();
            if !values.is_empty() {
                values.remove(0);
            }
            let data = format!("{id}{}", serde_json::Value::Array(values));
            vec![Frame::text(socket_packet('3', packet.namespace, &data))]
        }
        5 => vec![Frame::text(text.to_string())],
        _ => Vec::new(),
    }
}

async fn serve(stream: tokio::net::TcpStream, options: LegacyOptions, log: Arc<Mutex<Log>>) {
    // The `Err` type is tungstenite's own `ErrorResponse`; this callback never returns it.
    #[allow(clippy::result_large_err)]
    let callback = |request: &Request, response: Response| {
        if let Ok(mut log) = log.lock() {
            log.queries
                .push(request.uri().query().unwrap_or_default().to_string());
        }
        Ok(response)
    };
    let Ok(socket) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
        return;
    };
    let (mut sink, mut frames) = socket.split();
    let open = format!(
        r#"0{{"sid":"legacy","upgrades":[],"pingInterval":{},"pingTimeout":{}}}"#,
        options.ping_interval_ms, options.ping_timeout_ms
    );
    let mut greeting = vec![Frame::text(open)];
    if options.auto_join_root {
        greeting.push(Frame::text("40"));
    }
    for frame in greeting {
        if sink.send(frame).await.is_err() {
            return;
        }
    }
    while let Some(Ok(frame)) = frames.next().await {
        let (received, replies) = match frame {
            Frame::Text(text) => {
                let text = text.as_str().to_string();
                let replies = replies(&text, options);
                (Received::Text(text), replies)
            }
            Frame::Binary(bytes) => (Received::Binary(bytes.to_vec()), vec![Frame::Binary(bytes)]),
            Frame::Close(_) => break,
            _ => continue,
        };
        if let Ok(mut log) = log.lock() {
            log.frames.push(received);
        }
        for reply in replies {
            if sink.send(reply).await.is_err() {
                return;
            }
        }
    }
}
