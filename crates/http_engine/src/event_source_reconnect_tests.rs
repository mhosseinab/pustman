use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::stream;
use gpui::{BackgroundExecutor, Task, TestAppContext};

use super::{ReconnectPolicy, read_with_reconnect};

type Shared = Arc<Mutex<Vec<String>>>;

/// Starts the loop with a server that sends `bodies` in turn, one per connection, then
/// refuses. Returns the `Last-Event-ID` each connection sent and the task.
fn run(
    cx: &TestAppContext,
    policy: ReconnectPolicy,
    bodies: Vec<&'static str>,
) -> (Shared, Shared, Task<()>) {
    let sent_ids = Arc::new(Mutex::new(Vec::new()));
    let data = Arc::new(Mutex::new(Vec::new()));
    let executor: BackgroundExecutor = cx.executor();
    let task = executor.clone().spawn({
        let sent_ids = sent_ids.clone();
        let data = data.clone();
        let mut bodies = bodies.into_iter();
        async move {
            read_with_reconnect(
                policy,
                |last_event_id: &str| {
                    if let Ok(mut ids) = sent_ids.lock() {
                        ids.push(last_event_id.to_owned());
                    }
                    let body = bodies
                        .next()
                        .map(|body| stream::iter(vec![body.as_bytes().to_vec()]));
                    async move { body }
                },
                |delay| executor.timer(delay),
                |event| {
                    if let Ok(mut data) = data.lock() {
                        data.push(event.data);
                    }
                },
            )
            .await;
        }
    });
    (sent_ids, data, task)
}

fn enabled() -> ReconnectPolicy {
    ReconnectPolicy {
        enabled: true,
        max_attempts: 1,
    }
}

fn ids(sent: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    sent.lock().map(|ids| ids.clone()).unwrap_or_default()
}

#[gpui::test]
async fn reconnect_sends_last_event_id(cx: &mut TestAppContext) {
    let (sent, data, task) = run(cx, enabled(), vec!["id: 7\ndata: one\n\n", "data: two\n\n"]);
    for _ in 0..2 {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(3));
    }
    cx.run_until_parked();
    task.await;

    assert_eq!(ids(&sent), vec![String::new(), "7".into(), "7".into()]);
    let data = data.lock().map(|data| data.clone()).unwrap_or_default();
    assert_eq!(data, vec!["one".to_owned(), "two".to_owned()]);
}

#[gpui::test]
async fn retry_field_sets_delay(cx: &mut TestAppContext) {
    let (sent, _data, task) = run(cx, enabled(), vec!["retry: 500\ndata: x\n\n"]);
    cx.run_until_parked();
    assert_eq!(ids(&sent).len(), 1);

    cx.executor().advance_clock(Duration::from_millis(499));
    cx.run_until_parked();
    assert_eq!(ids(&sent).len(), 1, "reconnected before the retry delay");

    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert_eq!(
        ids(&sent).len(),
        2,
        "did not reconnect after the retry delay"
    );
    drop(task);
}

#[gpui::test]
async fn cancel_stops_reconnect_loop(cx: &mut TestAppContext) {
    let (sent, _data, task) = run(cx, enabled(), vec!["data: x\n\n", "data: y\n\n"]);
    cx.run_until_parked();
    assert_eq!(ids(&sent).len(), 1);

    drop(task);
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(ids(&sent).len(), 1, "a cancelled stream reconnected");
}
