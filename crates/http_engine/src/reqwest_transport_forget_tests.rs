//! A proxy settings change drops the cached clients that go through a manual proxy
//! — they hold its credentials — and keeps every other client and its pool.

use api_model::{HttpVersion, ProxyScheme};

use super::{ClientKey, ReqwestTransport, client_for, lock};
use crate::client_identity::ClientTls;
use crate::proxy::{ClientProxy, ProxyEndpoint};
use crate::transport::Transport;

fn key(proxy: ClientProxy) -> ClientKey {
    ClientKey {
        http_version: HttpVersion::Auto,
        verify_tls: true,
        proxy,
        tls: ClientTls::default(),
    }
}

#[test]
fn test_forgetting_proxy_clients_drops_only_manual_proxy_clients() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a tokio runtime");
    let transport = ReqwestTransport::new(runtime.handle().clone());
    let endpoint = ProxyEndpoint::new(ProxyScheme::Http, "127.0.0.1", 3128).expect("a valid proxy");
    let manual = key(ClientProxy::Manual {
        endpoint,
        credentials: None,
    });
    for key in [
        manual.clone(),
        key(ClientProxy::Direct),
        key(ClientProxy::System),
    ] {
        client_for(&transport.clients, key).expect("a client builds");
    }
    assert_eq!(lock(&transport.clients).len(), 3);

    transport.forget_proxy_clients();

    let cached = lock(&transport.clients);
    assert_eq!(cached.len(), 2, "direct and system clients stay");
    assert!(
        !cached.contains_key(&manual),
        "the manual proxy's client is gone"
    );
}
