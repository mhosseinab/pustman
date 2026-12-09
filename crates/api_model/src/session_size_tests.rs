//! A redacted message's size does not give away how long a masked secret was.

use crate::{Message, Payload, ProtocolFields, SecretValues, SessionMessageKind};

const SECRET: &str = "token-REDACTED-example";

#[test]
fn test_a_redacted_inline_message_reports_its_redacted_length_not_the_secret_length() {
    let text = format!("Authorization: {SECRET}");
    let message = Message {
        at: 1_767_225_600_000,
        kind: SessionMessageKind::Text,
        size: text.len() as u64,
        payload: Payload::Inline(text.into_bytes()),
        fields: ProtocolFields::None,
    };

    let redacted = message.redacted(&SecretValues::from_values([SECRET]));

    let Payload::Inline(bytes) = &redacted.payload else {
        panic!("an inline payload stays inline");
    };
    assert!(
        !bytes
            .windows(SECRET.len())
            .any(|window| window == SECRET.as_bytes())
    );
    assert_eq!(redacted.size, bytes.len() as u64);
}
