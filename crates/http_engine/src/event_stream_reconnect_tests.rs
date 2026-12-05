//! The reconnecting pump (REQ-SSE-03), driven by GPUI's fake clock: a drop is reported
//! and resumed with `Last-Event-ID` when the policy allows it, and never otherwise.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{CloseReason, SessionEvent};
use futures::stream;
use gpui::{Task, TestAppContext};

use super::EventStream;
use crate::event_source::ReconnectPolicy;

type Body = Vec<Result<Vec<u8>, &'static str>>;

/// Opens a reconnecting stream whose server answers each connection with the next of
/// `bodies`, then refuses. Returns the stream, the `Last-Event-ID` each connection was
/// given, and the running pump.
fn open(
    cx: &TestAppContext,
    policy: ReconnectPolicy,
    bodies: Vec<Body>,
) -> (EventStream, Arc<Mutex<Vec<String>>>, Task<()>) {
    let executor = cx.executor();
    let sent_ids = Arc::new(Mutex::new(Vec::new()));
    let mut bodies = bodies.into_iter();
    let (stream, pump) = EventStream::open_reconnecting(
        policy,
        {
            let sent_ids = sent_ids.clone();
            move |last_event_id: String| {
                if let Ok(mut ids) = sent_ids.lock() {
                    ids.push(last_event_id);
                }
                let body = bodies.next();
                async move {
                    body.map(stream::iter)
                        .ok_or_else(|| "The server refused the reconnect.".to_string())
                }
            }
        },
        {
            let executor = executor.clone();
            move |delay| executor.timer(delay)
        },
        |error: &'static str| format!("The stream broke: {error}"),
    );
    let pump = executor.spawn(pump);
    (stream, sent_ids, pump)
}

fn ids(sent_ids: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    sent_ids.lock().map(|ids| ids.clone()).unwrap_or_default()
}

/// Every event up to the close, each as a short label: `data:<text>`, `error:<text>`,
/// `closed:<reason>`.
async fn drain(stream: &EventStream) -> Vec<String> {
    let mut labels = Vec::new();
    while let Some(event) = stream.next().await {
        labels.push(match event {
            SessionEvent::Received(message) => {
                format!("data:{}", String::from_utf8_lossy(message.payload.bytes()))
            }
            SessionEvent::Error(error) => format!("error:{}", error.message),
            SessionEvent::Closed { reason } => format!(
                "closed:{}",
                match reason {
                    CloseReason::Client => "client",
                    CloseReason::Lost => "lost",
                    CloseReason::Server { .. } => "server",
                    CloseReason::Refused { .. } => "refused",
                }
            ),
            other => format!("other:{other:?}"),
        });
    }
    labels
}

fn dropped_after_event_seven() -> Body {
    vec![
        Ok(b"retry: 500\nid: 7\ndata: first\n\n".to_vec()),
        Err("connection reset"),
    ]
}

#[gpui::test]
async fn test_dropped_stream_resumes_with_last_event_id_after_the_retry_delay(
    cx: &mut TestAppContext,
) {
    let policy = ReconnectPolicy {
        enabled: true,
        max_attempts: 1,
    };
    let (stream, sent_ids, _pump) = open(
        cx,
        policy,
        vec![
            dropped_after_event_seven(),
            vec![Ok(b"data: second\n\n".to_vec())],
        ],
    );
    cx.run_until_parked();
    assert_eq!(ids(&sent_ids), vec![String::new()]);

    cx.executor().advance_clock(Duration::from_millis(499));
    cx.run_until_parked();
    assert_eq!(
        ids(&sent_ids),
        vec![String::new()],
        "no reconnect before the server's retry delay"
    );

    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert_eq!(ids(&sent_ids), vec![String::new(), "7".to_string()]);

    // The second connection ended cleanly; the third attempt is refused, which uses up
    // the one attempt allowed after a connection that delivered nothing.
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(
        ids(&sent_ids),
        vec![String::new(), "7".to_string(), "7".to_string()]
    );
    assert_eq!(
        drain(&stream).await,
        vec![
            "data:first",
            "error:The stream broke: connection reset",
            "data:second",
            "error:The server refused the reconnect.",
            "closed:lost",
        ]
    );
}

#[gpui::test]
async fn test_dropped_stream_does_not_reconnect_when_the_setting_is_off(cx: &mut TestAppContext) {
    let (stream, sent_ids, _pump) = open(
        cx,
        ReconnectPolicy::default(),
        vec![
            dropped_after_event_seven(),
            vec![Ok(b"data: never\n\n".to_vec())],
        ],
    );
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();

    assert_eq!(ids(&sent_ids), vec![String::new()]);
    assert_eq!(
        drain(&stream).await,
        vec![
            "data:first",
            "error:The stream broke: connection reset",
            "closed:lost",
        ]
    );
}

#[gpui::test]
async fn test_stopping_a_stream_cancels_its_pending_reconnect(cx: &mut TestAppContext) {
    let policy = ReconnectPolicy {
        enabled: true,
        max_attempts: 10,
    };
    let (stream, sent_ids, _pump) = open(
        cx,
        policy,
        vec![
            dropped_after_event_seven(),
            vec![Ok(b"data: never\n\n".to_vec())],
        ],
    );
    cx.run_until_parked();
    stream.stop();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();

    assert_eq!(ids(&sent_ids), vec![String::new()]);
    assert_eq!(
        drain(&stream).await.last().map(String::as_str),
        Some("closed:client")
    );
}
