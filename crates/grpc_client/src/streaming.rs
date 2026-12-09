//! Streaming calls (REQ-GRPC-06): server-streaming, client-streaming and bidirectional
//! calls as a [`SessionEvent`] session the Message log shows.
//!
//! - [`start_stream`] returns a [`GrpcStreamHandle`] (send, half-close, cancel) and the
//!   [`GrpcStreamEvents`] stream. Dropping the events stream cancels the call.
//! - Every message carries its per-direction index in [`ProtocolFields::Grpc`].
//! - The session ends with one `Closed`: `Server { code, reason }` holds the gRPC status
//!   code and message; the full status, headers and trailers are [`GrpcStreamEvents::end`].
//! - A server-streaming method takes the request's own message and half-closes at once;
//!   client and bidirectional streams send only what [`GrpcStreamHandle::send`] is given.

use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use api_model::{
    CloseReason, ConnectionDetails, GrpcRequest, Message, NetworkSettings, Payload, ProtocolFields,
    SessionError, SessionEvent, SessionMessageKind,
};
use futures::channel::{mpsc, oneshot};
use futures::{Stream, StreamExt as _};
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, MethodDescriptor};
use secrets::SecretStore;
use tokio::task::JoinHandle;
use tonic::Request;
use tonic::codegen::http;
use tonic::metadata::MetadataMap;

use crate::grpc_channel::NotGrpc;
use crate::message_json::{self, MessageError};
use crate::unary::{
    DynamicCodec, GrpcError, GrpcStatus, code_name, connect, find_method, from_status, metadata,
    method_path, pairs,
};

/// How a stream ended: its status and the metadata the server sent.
#[derive(Clone, Debug, PartialEq)]
pub struct GrpcStreamEnd {
    pub status: GrpcStatus,
    /// Response headers; `-bin` values base64-encoded.
    pub headers: Vec<(String, String)>,
    /// Response trailers; `-bin` values base64-encoded.
    pub trailers: Vec<(String, String)>,
}

#[derive(Debug, thiserror::Error)]
pub enum GrpcStreamError {
    #[error("The request stream is closed; start a new call to send more messages.")]
    Closed,
    #[error("The message is invalid: {0}")]
    Message(#[from] MessageError),
}

/// Sends on, half-closes and cancels a running stream.
pub struct GrpcStreamHandle {
    input: MessageDescriptor,
    outgoing: Mutex<Option<mpsc::UnboundedSender<DynamicMessage>>>,
    events: mpsc::UnboundedSender<SessionEvent>,
    sent: AtomicU64,
    cancel: Mutex<Option<oneshot::Sender<()>>>,
}

impl GrpcStreamHandle {
    /// Send one message, given as proto3 JSON.
    ///
    /// # Errors
    ///
    /// The JSON does not fit the method's input, or the stream was half-closed or ended.
    pub fn send(&self, message: &str) -> Result<(), GrpcStreamError> {
        let parsed = message_json::parse(message, &self.input)?;
        let outgoing = lock(&self.outgoing);
        let sender = outgoing.as_ref().ok_or(GrpcStreamError::Closed)?;
        let index = self.sent.fetch_add(1, Ordering::SeqCst);
        // Logged before the frame is queued, so `Sent` never trails the reply it caused.
        self.events
            .unbounded_send(SessionEvent::Sent(json_message(message.to_string(), index)))
            .map_err(|_closed| GrpcStreamError::Closed)?;
        sender
            .unbounded_send(parsed)
            .map_err(|_closed| GrpcStreamError::Closed)
    }

    /// End the request stream; replies keep arriving until the server's status.
    pub fn half_close(&self) {
        lock(&self.outgoing).take();
    }

    /// Stop the call; the session closes with a `CANCELLED` status.
    pub fn cancel(&self) {
        self.half_close();
        if let Some(cancel) = lock(&self.cancel).take() {
            // The driver is already gone when this fails: nothing is left to cancel.
            cancel.send(()).ok();
        }
    }
}

/// The session's events, ending with `Closed`. Dropping it cancels the call.
pub struct GrpcStreamEvents {
    receiver: mpsc::UnboundedReceiver<SessionEvent>,
    task: JoinHandle<()>,
    end: Arc<Mutex<Option<GrpcStreamEnd>>>,
    closed: bool,
}

impl GrpcStreamEvents {
    /// The final status, headers and trailers, once `Closed` was handed out; `None` when
    /// the call never reached a status (it could not connect).
    pub fn end(&self) -> Option<GrpcStreamEnd> {
        lock(&self.end).clone()
    }
}

impl Stream for GrpcStreamEvents {
    type Item = SessionEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<SessionEvent>> {
        let this = self.get_mut();
        if this.closed {
            return Poll::Ready(None);
        }
        let polled = this.receiver.poll_next_unpin(cx);
        if let Poll::Ready(Some(SessionEvent::Closed { .. })) = &polled {
            this.closed = true;
        }
        polled
    }
}

impl Drop for GrpcStreamEvents {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Start a streaming call. Must run on a tokio runtime.
///
/// # Errors
///
/// [`GrpcError`] when the call cannot start: unknown method, invalid message or
/// metadata. Connection failures arrive as session events.
pub fn start_stream(
    request: &GrpcRequest,
    pool: &DescriptorPool,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
) -> Result<(GrpcStreamHandle, GrpcStreamEvents), GrpcError> {
    let method = find_method(request, pool)?;
    let metadata = metadata(request)?;
    let path = method_path(request)?;
    let first = if method.is_client_streaming() {
        None
    } else {
        message_json::parse(&request.message, &method.input())?;
        Some(request.message.clone())
    };

    let (events_sender, events_receiver) = mpsc::unbounded();
    let (outgoing_sender, outgoing_receiver) = mpsc::unbounded();
    let (cancel_sender, cancel_receiver) = oneshot::channel();
    let handle = GrpcStreamHandle {
        input: method.input(),
        outgoing: Mutex::new(Some(outgoing_sender)),
        events: events_sender.clone(),
        sent: AtomicU64::new(0),
        cancel: Mutex::new(Some(cancel_sender)),
    };
    events_sender
        .unbounded_send(SessionEvent::Connecting {
            target: request.target.clone(),
        })
        .ok();
    if let Some(first) = first {
        handle.send(&first).map_err(|error| match error {
            GrpcStreamError::Message(error) => GrpcError::Message(error),
            GrpcStreamError::Closed => GrpcError::Connect(error.to_string()),
        })?;
        handle.half_close();
    }

    let end = Arc::new(Mutex::new(None));
    let call = Call {
        request: request.clone(),
        pool: pool.clone(),
        network: network.clone(),
        secrets,
        method,
        metadata,
        path,
        events: events_sender,
    };
    let task = tokio::spawn({
        let end = end.clone();
        async move {
            let events = call.events.clone();
            let cancelled = async {
                // A dropped handle is not a cancel: only `cancel()` (or dropping the
                // events stream, which aborts this task) stops the call.
                if cancel_receiver.await.is_err() {
                    futures::future::pending::<()>().await;
                }
            };
            let (outcome, reason) = tokio::select! {
                outcome = call.run(outgoing_receiver) => match outcome {
                    Ok(stream_end) => {
                        let reason = CloseReason::Server {
                            code: u16::try_from(stream_end.status.code).ok(),
                            reason: stream_end.status.message.clone(),
                        };
                        (Some(stream_end), reason)
                    }
                    Err(error) => {
                        events
                            .unbounded_send(SessionEvent::Error(SessionError {
                                message: error.to_string(),
                            }))
                            .ok();
                        (None, CloseReason::Lost)
                    }
                },
                () = cancelled => (Some(cancelled_end()), CloseReason::Client),
            };
            *lock(&end) = outcome;
            events.unbounded_send(SessionEvent::Closed { reason }).ok();
        }
    });

    Ok((
        handle,
        GrpcStreamEvents {
            receiver: events_receiver,
            task,
            end,
            closed: false,
        },
    ))
}

/// Everything the driver task needs.
struct Call {
    request: GrpcRequest,
    pool: DescriptorPool,
    network: NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
    method: MethodDescriptor,
    metadata: MetadataMap,
    path: http::uri::PathAndQuery,
    events: mpsc::UnboundedSender<SessionEvent>,
}

impl Call {
    async fn run(
        &self,
        outgoing: mpsc::UnboundedReceiver<DynamicMessage>,
    ) -> Result<GrpcStreamEnd, GrpcError> {
        let channel = connect(&self.request, &self.network, self.secrets.clone()).await?;
        let mut grpc = tonic::client::Grpc::new(channel);
        grpc.ready()
            .await
            .map_err(|error| GrpcError::Connect(error.to_string()))?;

        let request_headers = pairs(&self.metadata);
        let mut outgoing = Request::new(outgoing);
        *outgoing.metadata_mut() = self.metadata.clone();
        if let Some(deadline) = self.request.deadline_ms {
            outgoing.set_timeout(Duration::from_millis(deadline));
        }
        let codec = DynamicCodec::new(self.method.output());
        let response = match grpc.streaming(outgoing, self.path.clone(), codec).await {
            Ok(response) => response,
            Err(status) => {
                if let Some(not_grpc) = NotGrpc::behind(&status) {
                    return Err(GrpcError::NotGrpc(not_grpc));
                }
                return Ok(self.end_with(&status, Vec::new()));
            }
        };
        let headers = pairs(response.metadata());
        self.emit(SessionEvent::Connected {
            details: ConnectionDetails {
                request_headers,
                // gRPC has no handshake status: HTTP/2 always answers 200 and the call's
                // outcome is its grpc-status, which the Ended row reports.
                response_status: None,
                response_headers: headers.clone(),
                protocol: None,
            },
        });

        let mut replies = response.into_inner();
        let mut index = 0;
        loop {
            match replies.message().await {
                Ok(Some(reply)) => {
                    let message = json_message(message_json::to_json(&reply), index);
                    self.emit(SessionEvent::Received(message));
                    index += 1;
                }
                Ok(None) => break,
                Err(status) => return Ok(self.end_with(&status, headers)),
            }
        }
        let trailers = match replies.trailers().await {
            Ok(trailers) => trailers.map(|map| pairs(&map)).unwrap_or_default(),
            Err(status) => return Ok(self.end_with(&status, headers)),
        };
        Ok(GrpcStreamEnd {
            status: GrpcStatus {
                code_name: code_name(tonic::Code::Ok),
                code: 0,
                message: String::new(),
                details_json: None,
            },
            headers,
            trailers,
        })
    }

    fn end_with(&self, status: &tonic::Status, headers: Vec<(String, String)>) -> GrpcStreamEnd {
        let response = from_status(status, headers, &self.pool);
        GrpcStreamEnd {
            status: response.status,
            headers: response.headers,
            trailers: response.trailers,
        }
    }

    fn emit(&self, event: SessionEvent) {
        // The events stream was dropped, which aborts this task right after.
        self.events.unbounded_send(event).ok();
    }
}

fn cancelled_end() -> GrpcStreamEnd {
    GrpcStreamEnd {
        status: GrpcStatus {
            code_name: code_name(tonic::Code::Cancelled),
            code: i32::from(tonic::Code::Cancelled),
            message: "Cancelled by the client".into(),
            details_json: None,
        },
        headers: Vec::new(),
        trailers: Vec::new(),
    }
}

fn json_message(json: String, index: u64) -> Message {
    let bytes = json.into_bytes();
    Message {
        at: now_millis(),
        kind: SessionMessageKind::Json,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        payload: Payload::Inline(bytes),
        fields: ProtocolFields::Grpc {
            message_index: index,
        },
    }
}

/// Milliseconds since the Unix epoch, as [`Message::at`] counts.
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

/// A poisoned lock still holds usable state.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
#[path = "streaming_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "streaming_status_tests.rs"]
mod status_tests;
