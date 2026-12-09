//! The raw ring at its exact limit: [`RAW_BUFFER_BYTES`] received bytes are all kept and
//! nothing is called dropped; one byte more drops exactly the first byte.

use futures::stream;

use super::{EventStream, RAW_BUFFER_BYTES, RawSnapshot};

/// What the ring holds once `chunks` all arrived.
async fn received(chunks: Vec<Vec<u8>>) -> RawSnapshot {
    let chunks: Vec<Result<Vec<u8>, ()>> = chunks.into_iter().map(Ok).collect();
    let (stream, pump) = EventStream::open(stream::iter(chunks), |()| String::new());
    pump.await;
    stream.raw()
}

/// `len` bytes of an event stream whose first byte is `first`: the rest are comment-free
/// filler, so no event is ever completed.
fn bytes_starting_with(first: u8, len: usize) -> Vec<u8> {
    let mut bytes = vec![b'x'; len];
    if let Some(head) = bytes.first_mut() {
        *head = first;
    }
    bytes
}

#[tokio::test]
async fn exactly_the_ring_size_is_kept_whole_and_not_called_truncated() {
    let sent = bytes_starting_with(b'A', RAW_BUFFER_BYTES);

    let raw = received(vec![sent.clone()]).await;

    assert_eq!(raw.bytes.len(), RAW_BUFFER_BYTES);
    assert_eq!(raw.dropped, 0, "nothing fell off at the limit itself");
    assert!(!raw.is_truncated(), "a full ring is not a truncated one");
    assert_eq!(raw.bytes, sent, "every byte is kept as sent");
}

#[tokio::test]
async fn one_byte_over_the_ring_size_drops_exactly_the_first_byte() {
    let mut sent = bytes_starting_with(b'A', RAW_BUFFER_BYTES);
    // Arriving as its own chunk: the limit is crossed by a later append, not inside one.
    let raw = received(vec![sent.clone(), b"Z".to_vec()]).await;

    assert_eq!(raw.bytes.len(), RAW_BUFFER_BYTES, "never over the limit");
    assert_eq!(raw.dropped, 1, "exactly one byte fell off");
    assert!(raw.is_truncated());
    sent.remove(0);
    sent.push(b'Z');
    assert_eq!(raw.bytes, sent, "the oldest byte went, the newest is kept");
}
