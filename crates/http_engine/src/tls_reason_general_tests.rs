//! rustls' `Error::General` carries free text from the platform verifier, which can name
//! the requested host; none of it reaches the reason the user sees.

use super::tls_reason;

#[test]
fn test_a_general_rustls_error_keeps_none_of_its_free_text() {
    let reason = tls_reason("unexpected error: OS trust failure for token-REDACTED.example.test");
    assert!(!reason.contains("example.test"), "{reason}");
    assert_eq!(reason, "the TLS handshake failed with an unexpected error");
}
