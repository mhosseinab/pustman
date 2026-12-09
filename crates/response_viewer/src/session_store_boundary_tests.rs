//! A secret that straddles the 4 KB preview / spill-file boundary is masked before the
//! payload is cut in two: neither the in-memory preview, nor the spill file, nor the
//! export holds any part of it.

use api_model::{
    MASK, Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind,
};

use super::*;

/// A fake session secret: obviously not a real credential (tests.md).
const FAKE_SECRET: &str = "token-REDACTED-example";

#[test]
fn test_a_secret_across_the_preview_boundary_reaches_neither_preview_nor_spill_file_nor_export() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::from_values([FAKE_SECRET]));

    // The secret starts 10 bytes before the preview ends: unmasked, its head would stay
    // in memory and its tail land in the spill file.
    let start = PREVIEW_LEN - 10;
    let mut text = vec![b'a'; start];
    text.extend_from_slice(FAKE_SECRET.as_bytes());
    text.resize(SPILL_THRESHOLD + 100, b'z');
    runtime
        .block_on(store.push(SessionEvent::Received(Message {
            at: 1_700_000_000_000,
            kind: SessionMessageKind::Text,
            size: text.len() as u64,
            payload: Payload::Inline(text),
            fields: ProtocolFields::None,
        })))
        .expect("the push must succeed");

    let Some(SessionEvent::Received(Message {
        payload: Payload::Spilled { path, prefix, .. },
        ..
    })) = store.events().first()
    else {
        panic!("a payload over the threshold is spilled");
    };
    let tail = std::fs::read(path).expect("the spill file must exist");
    let head = &FAKE_SECRET.as_bytes()[..10];
    let rest = &FAKE_SECRET.as_bytes()[10..];
    assert!(
        !prefix.windows(head.len()).any(|window| window == head),
        "the preview holds no part of the secret"
    );
    assert!(
        !tail.windows(rest.len()).any(|window| window == rest),
        "the spill file holds no part of the secret"
    );
    let mut whole = prefix.clone();
    whole.extend_from_slice(&tail);
    let whole = String::from_utf8(whole).expect("the masked payload is UTF-8");
    assert!(
        whole
            .get(start..)
            .is_some_and(|after| after.starts_with(MASK)),
        "the mask stands where the secret was"
    );

    let mut exported = Vec::new();
    store
        .export_jsonl(&mut exported)
        .expect("the export must succeed");
    let exported = String::from_utf8(exported).expect("the export is UTF-8");
    assert!(
        !exported.contains(FAKE_SECRET) && !exported.contains("REDACTED-example"),
        "the export holds no part of the secret"
    );
    assert!(exported.contains(MASK), "the export carries the mask");
}
