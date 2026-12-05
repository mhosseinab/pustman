//! An in-process Socket.IO v4 server (socketioxide on hyper) on 127.0.0.1 for tests:
//! - namespace `/admin` records each auth payload, rejects any whose `token` is not
//!   [`GOOD_TOKEN`] with `connect_error` "invalid token", and echoes `echo` events;
//! - namespace `/kick` disconnects every socket right after it connected.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use hyper_util::rt::TokioIo;
use serde_json::Value;
use socketioxide::SocketIo;
use socketioxide::extract::{Data, SocketRef};
use socketioxide::handler::ConnectHandler;
use tokio::net::TcpListener;

/// The token `/admin` accepts. Obviously fake.
pub const GOOD_TOKEN: &str = "token-REDACTED-example";

#[derive(Debug)]
struct InvalidToken;

impl std::fmt::Display for InvalidToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid token")
    }
}

pub struct TestSocketIoServer {
    address: SocketAddr,
    auth_payloads: Arc<Mutex<Vec<Value>>>,
}

impl TestSocketIoServer {
    /// Start serving on `runtime`.
    ///
    /// # Errors
    ///
    /// When no loopback port can be bound.
    pub fn start(runtime: &tokio::runtime::Handle) -> std::io::Result<Self> {
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0"))?;
        let address = listener.local_addr()?;
        let auth_payloads = Arc::new(Mutex::new(Vec::new()));
        let _guard = runtime.enter();
        let (service, io) = SocketIo::new_svc();
        let check = {
            let auth_payloads = auth_payloads.clone();
            move |Data(auth): Data<Value>| {
                let auth_payloads = auth_payloads.clone();
                async move {
                    let good = auth.get("token").and_then(Value::as_str) == Some(GOOD_TOKEN);
                    if let Ok(mut payloads) = auth_payloads.lock() {
                        payloads.push(auth);
                    }
                    if good { Ok(()) } else { Err(InvalidToken) }
                }
            }
        };
        io.ns(
            "/admin",
            {
                async |socket: SocketRef| {
                    socket.on(
                        "echo",
                        async |socket: SocketRef, Data(data): Data<Value>| {
                            if socket.emit("echo", &data).is_err() {
                                log::debug!("the test server could not echo");
                            }
                        },
                    );
                }
            }
            .with(check),
        );
        io.ns("/kick", async |socket: SocketRef| {
            if socket.disconnect().is_err() {
                log::debug!("the test server could not disconnect a socket");
            }
        });
        runtime.spawn(async move {
            while let Ok((stream, _peer)) = listener.accept().await {
                let service = service.clone();
                tokio::spawn(async move {
                    let connection = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades();
                    if connection.await.is_err() {
                        log::debug!("a test Socket.IO connection ended with an error");
                    }
                });
            }
        });
        Ok(Self {
            address,
            auth_payloads,
        })
    }

    /// `http://127.0.0.1:<port>`.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Every auth payload `/admin` received, in order.
    pub fn auth_payloads(&self) -> Vec<Value> {
        self.auth_payloads
            .lock()
            .map(|payloads| payloads.clone())
            .unwrap_or_default()
    }
}
