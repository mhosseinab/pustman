//! The raw ring: the stream keeps the bytes exactly as they arrived, up to
//! [`RAW_BUFFER_BYTES`], drops the oldest beyond that and says how many it dropped; its
//! change signal ends with the stream.

use futures::StreamExt as _;
use futures::stream;

use super::{EventStream, RAW_BUFFER_BYTES};

#[tokio::test]
async fn raw_buffer_truncates_with_notice() {
    let head = b": keep-alive\r\ndata: first\r\n\r\n".to_vec();
    let filler = vec![b'x'; RAW_BUFFER_BYTES];
    let tail = b"\ndata: last\n\n".to_vec();
    let chunks: Vec<Result<Vec<u8>, ()>> = vec![Ok(head.clone()), Ok(filler), Ok(tail.clone())];
    let (stream, pump) = EventStream::open(stream::iter(chunks), |()| String::new());
    let mut changes = stream.raw_changes();

    let before = stream.raw();
    assert!(
        before.bytes.is_empty() && !before.is_truncated(),
        "nothing is received before the pump runs"
    );
    pump.await;

    let raw = stream.raw();
    assert_eq!(
        raw.bytes.len(),
        RAW_BUFFER_BYTES,
        "the ring is full, never over"
    );
    assert!(
        raw.is_truncated(),
        "the snapshot says older bytes were dropped"
    );
    let total = head.len() + RAW_BUFFER_BYTES + tail.len();
    assert_eq!(
        raw.dropped,
        u64::try_from(total - RAW_BUFFER_BYTES).expect("a small count"),
        "exactly the oldest overflow is dropped"
    );
    assert!(
        raw.bytes.ends_with(&tail),
        "the newest bytes are kept as sent"
    );
    assert_eq!(changes.next().await, Some(()), "the growth was signalled");
    assert_eq!(
        changes.next().await,
        None,
        "the signal ends with the stream"
    );
    assert_eq!(
        stream.raw_changes().next().await,
        None,
        "a listener after the end ends at once"
    );
}
