//! A plain-http hop through an HTTPS proxy trusts the CA bundle for the proxy's own TLS
//! session, and never presents a client certificate to it (REQ-HTTP-10/11).

use api_model::{ClientCertificateKind, ProxyMode, ProxyScheme};
use url::Url;

use super::SendTls;
use crate::client_identity::tests::{Authority, HOST, settings, write};
use crate::request::SendSettings;

fn through_proxy(mut settings: SendSettings, scheme: ProxyScheme) -> SendSettings {
    settings.network.proxy.mode = ProxyMode::Manual {
        scheme,
        host: "proxy.example".to_string(),
        port: 3128,
        auth_secret: None,
    };
    settings
}

#[tokio::test]
async fn test_a_plain_http_hop_through_an_https_proxy_trusts_the_ca_bundle_only() {
    let directory = tempfile::tempdir().expect("a temp dir");
    let bundle = write(
        directory.path(),
        "proxy-ca.pem",
        Authority::new("pustman test proxy CA").pem(),
    );
    let certificate = ClientCertificateKind::Pem {
        cert_path: directory.path().join("client.crt"),
        key_path: directory.path().join("client.key"),
    };
    let url = Url::parse(&format!("http://{HOST}.example/")).expect("a URL");
    let base = settings(Some(bundle), Some(certificate));

    let tls = SendTls::new(None)
        .for_hop(&through_proxy(base.clone(), ProxyScheme::Https), &url)
        .await
        .expect("the bundle loads");
    assert!(
        tls.roots.is_some(),
        "the HTTPS proxy's TLS gets the CA bundle"
    );
    assert!(
        tls.identity.is_none(),
        "no client certificate goes to a proxy"
    );

    let tls = SendTls::new(None)
        .for_hop(&through_proxy(base, ProxyScheme::Http), &url)
        .await
        .expect("nothing to load");
    assert!(
        tls.roots.is_none(),
        "a plain-http hop through an HTTP proxy has no TLS"
    );
}
