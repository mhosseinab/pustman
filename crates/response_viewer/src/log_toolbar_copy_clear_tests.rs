//! A copy of a spilled payload holds the payload's file: a Clear while the copy reads
//! it does not delete it out from under the read.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};

use crate::session_store::{SPILL_THRESHOLD, SessionStore};

#[test]
fn test_a_held_spill_file_survives_a_clear_until_the_reader_drops_it() {
    let big = vec![b'a'; SPILL_THRESHOLD + 1];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    runtime
        .block_on(store.push(SessionEvent::Received(Message {
            at: 1_700_000_000_000,
            kind: SessionMessageKind::Text,
            size: big.len() as u64,
            payload: Payload::Inline(big),
            fields: ProtocolFields::None,
        })))
        .expect("the push must succeed");
    let Some(SessionEvent::Received(Message {
        payload: Payload::Spilled { path, .. },
        ..
    })) = store.event(0).cloned()
    else {
        panic!("a payload over the threshold is spilled");
    };

    let held = store.spill_file(0).expect("the spilled event has a file");
    drop(store.clear());
    assert!(path.exists(), "the reader's handle keeps the file");

    drop(held);
    assert!(!path.exists(), "the file goes once the reader is done");
}
