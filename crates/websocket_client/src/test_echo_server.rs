//! An in-process WebSocket echo server on 127.0.0.1 for tests: it records each upgrade
//! request's headers, accepts the first offered subprotocol, echoes every data frame and
//! counts the connections that ended.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::HeaderValue;

/// The upgrade headers of one connection, names lowercase, in order.
pub type UpgradeHeaders = Vec<(String, String)>;

pub struct TestEchoServer {
    address: SocketAddr,
    upgrades: Arc<Mutex<Vec<UpgradeHeaders>>>,
    closed: Arc<AtomicUsize>,
}

impl TestEchoServer {
    /// Start serving on `runtime`.
    ///
    /// # Errors
    ///
    /// When no loopback port can be bound.
    pub fn start(runtime: &tokio::runtime::Handle) -> std::io::Result<Self> {
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0"))?;
        let address = listener.local_addr()?;
        let upgrades = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicUsize::new(0));
        runtime.spawn({
            let upgrades = upgrades.clone();
            let closed = closed.clone();
            async move {
                while let Ok((stream, _peer)) = listener.accept().await {
                    tokio::spawn(serve(stream, upgrades.clone(), closed.clone()));
                }
            }
        });
        Ok(Self {
            address,
            upgrades,
            closed,
        })
    }

    /// `ws://127.0.0.1:<port>` plus `path`.
    pub fn url(&self, path: &str) -> String {
        format!("ws://{}{path}", self.address)
    }

    /// The upgrade headers of every connection so far.
    pub fn upgrades(&self) -> Vec<UpgradeHeaders> {
        self.upgrades
            .lock()
            .map(|upgrades| upgrades.clone())
            .unwrap_or_default()
    }

    /// How many connections have ended.
    pub fn closed_connections(&self) -> usize {
        self.closed.load(Ordering::SeqCst)
    }
}

async fn serve(
    stream: tokio::net::TcpStream,
    upgrades: Arc<Mutex<Vec<UpgradeHeaders>>>,
    closed: Arc<AtomicUsize>,
) {
    // The `Err` type is tungstenite's own `ErrorResponse`; this callback never returns it.
    #[allow(clippy::result_large_err)]
    let callback = |request: &Request, mut response: Response| {
        let headers: UpgradeHeaders = request
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        let offered = request
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(',').next())
            .map(|first| first.trim().to_string());
        if let Some(first) = offered
            && let Ok(value) = HeaderValue::from_str(&first)
        {
            response
                .headers_mut()
                .insert("sec-websocket-protocol", value);
        }
        if let Ok(mut upgrades) = upgrades.lock() {
            upgrades.push(headers);
        }
        Ok(response)
    };
    if let Ok(socket) = tokio_tungstenite::accept_hdr_async(stream, callback).await {
        let (mut sink, mut frames) = socket.split();
        while let Some(Ok(frame)) = frames.next().await {
            if frame.is_close() {
                break;
            }
            if (frame.is_text() || frame.is_binary()) && sink.send(frame).await.is_err() {
                break;
            }
        }
    }
    closed.fetch_add(1, Ordering::SeqCst);
}
