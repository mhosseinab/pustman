//! A secret that spans the blank line between a raw text's head and body is still masked.

use api_model::{MASK, SecretValues};

use super::redact_raw;

#[test]
fn test_a_secret_spanning_the_head_and_body_blank_line_is_masked() {
    let secret = "tail-REDACTED\n\nhead-example";
    let secrets = SecretValues::from_values([secret]);
    let raw = "HTTP/1.1 200 OK\nX-Echo: tail-REDACTED\n\nhead-example and the rest";

    let redacted = redact_raw(raw, &secrets);

    assert!(!redacted.contains("tail-REDACTED"), "{redacted:?}");
    assert!(!redacted.contains("head-example"), "{redacted:?}");
    assert_eq!(
        redacted,
        format!("HTTP/1.1 200 OK\nX-Echo: {MASK} and the rest")
    );
}
