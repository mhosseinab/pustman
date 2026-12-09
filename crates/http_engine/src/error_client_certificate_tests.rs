//! A server that refuses the client certificate (mutual TLS) is answered with a fix that
//! points at the certificate, never with "disable verification", which cannot help.

use crate::TransportError;

fn tls(reason: &str) -> TransportError {
    TransportError::Tls {
        reason: reason.to_string(),
    }
}

#[test]
fn test_a_rejected_client_certificate_suggests_checking_the_certificate() {
    for alert in [
        "CertificateRequired",
        "BadCertificate",
        "UnknownCA",
        "AccessDenied",
    ] {
        let error = tls(&format!("received fatal alert: {alert}"));
        assert!(error.is_client_certificate_rejection(), "{alert}");
        assert!(
            !error.suggested_fix().contains("disable verification"),
            "{alert}: {}",
            error.suggested_fix()
        );
        assert!(error.suggested_fix().contains("client certificate"));
    }
}

#[test]
fn test_an_untrusted_server_certificate_still_offers_disabling_verification() {
    let error = tls("invalid peer certificate: UnknownIssuer");
    assert!(!error.is_client_certificate_rejection());
    assert!(error.suggested_fix().contains("disable verification"));
}
