//! A client certificate taken out of the settings, or re-pointed at other files, leaves
//! no cached client holding its key (REQ-HTTP-10).

use api_model::ClientCertificateKind;
use rcgen::ExtendedKeyUsagePurpose;

use crate::ReqwestTransport;
use crate::client_identity::tests::{Authority, send, settings, start_server, write};

#[tokio::test]
async fn test_a_removed_or_repointed_certificate_evicts_the_client_holding_its_key() {
    let server_ca = Authority::new("pustman test server CA");
    let client_ca = Authority::new("pustman test client CA");
    let server = start_server(&server_ca, None).await;
    let directory = tempfile::tempdir().expect("a temp dir");
    let ca_bundle = write(directory.path(), "server-ca.pem", server_ca.pem());
    let transport = ReqwestTransport::new(tokio::runtime::Handle::current());
    let certificate_at = |name: &str| {
        let (certificate, key) =
            client_ca.issue(&["client.test"], ExtendedKeyUsagePurpose::ClientAuth);
        ClientCertificateKind::Pem {
            cert_path: write(directory.path(), &format!("{name}.crt"), certificate.pem()),
            key_path: write(
                directory.path(),
                &format!("{name}.key"),
                key.serialize_pem(),
            ),
        }
    };
    let first = certificate_at("first");
    let second = certificate_at("second");

    send(
        &transport,
        &server.url,
        settings(Some(ca_bundle.clone()), Some(first.clone())),
    )
    .await
    .expect("the first certificate's send");
    assert!(format!("{transport:?}").contains("first.crt"));

    send(
        &transport,
        &server.url,
        settings(Some(ca_bundle.clone()), None),
    )
    .await
    .expect("the send without a certificate");
    let debug = format!("{transport:?}");
    assert!(
        !debug.contains("LoadedIdentity"),
        "a removed certificate's client is still cached: {debug}"
    );

    send(
        &transport,
        &server.url,
        settings(Some(ca_bundle.clone()), Some(first)),
    )
    .await
    .expect("the first certificate's send again");
    send(
        &transport,
        &server.url,
        settings(Some(ca_bundle), Some(second)),
    )
    .await
    .expect("the re-pointed certificate's send");
    let debug = format!("{transport:?}");
    assert_eq!(debug.matches("LoadedIdentity").count(), 1, "{debug}");
    assert!(debug.contains("second.crt"), "{debug}");
    assert!(
        !debug.contains("first.crt"),
        "the client of the files the setting no longer names is still cached: {debug}"
    );
}
