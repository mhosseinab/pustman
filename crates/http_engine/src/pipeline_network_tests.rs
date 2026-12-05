//! The network settings reach every send — the request's own proxy bypass through
//! the pipeline, the app's `network` settings through `HttpClient::set_network_settings`,
//! and the OAuth 2.0 token POSTs a send makes or the UI asks for. The app's settings
//! store driving the setter is proven end to end in `integration_tests`
//! (`network_settings_wiring.rs`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use api_model::{
    ClientAuthentication, NetworkSettings, OAuth2Auth, OAuth2Grant, ProxyConfig, ProxyMode,
    ProxyScheme, RequestSettings, SecretRef,
};
use futures::future::BoxFuture;
use gpui::{AppContext, TestAppContext};
use secrets::MemorySecretStore;
use variables::{DynamicValues, ScopeStack};

use crate::oauth2_grants::{TokenNetwork, request_token_on_network};
use crate::oauth2_tokens_test_support::{
    ACCESS_TOKEN, API_URL, REFRESH_TOKEN, REFRESHED_TOKEN, TOKEN_URL, client, oauth2_request,
    send_input, store_tokens, token_reply, token_set,
};
use crate::{FakeTransport, resolve_request};

/// The app's network settings: a manual proxy whose credentials are a keychain entry,
/// and one `NO_PROXY` range.
fn app_network() -> NetworkSettings {
    NetworkSettings {
        proxy: ProxyConfig {
            mode: ProxyMode::Manual {
                scheme: ProxyScheme::Socks5,
                host: "proxy.example.test".to_string(),
                port: 1080,
                auth_secret: Some(SecretRef::new("corp-proxy")),
            },
            no_proxy: vec!["10.0.0.0/8".to_string()],
        },
        ..NetworkSettings::default()
    }
}

#[test]
fn test_the_request_proxy_bypass_reaches_the_send_settings() {
    for (bypass, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
        let mut request = oauth2_request();
        request.settings = Some(RequestSettings {
            proxy_bypass: bypass,
            ..RequestSettings::default()
        });
        let (resolved, _warnings) =
            resolve_request(&request, &ScopeStack::new(), &mut DynamicValues::new())
                .expect("the request resolves");
        assert_eq!(resolved.settings.proxy_bypass, expected, "{bypass:?}");
    }
}

#[gpui::test]
async fn test_a_send_and_its_token_refresh_use_the_app_network_settings(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, token_reply(REFRESHED_TOKEN));
    transport.push_response(Duration::ZERO, 200, "ok");
    let client = client(cx, &transport);
    client.update(cx, |client, _| client.set_network_settings(app_network()));
    let secrets = Arc::new(MemorySecretStore::new());
    let mut request = oauth2_request();
    request.settings = Some(RequestSettings {
        proxy_bypass: Some(true),
        ..RequestSettings::default()
    });
    let expired = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::minutes(-5)),
        Some(REFRESH_TOKEN),
    );
    store_tokens(cx, &client, &secrets, &request, &expired);

    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request, &secrets), cx)
        })
        .await
        .expect("the send succeeds after the refresh");

    let requests = transport.requests();
    let urls: Vec<&str> = requests
        .iter()
        .map(|request| request.url.as_str())
        .collect();
    assert_eq!(urls, [TOKEN_URL, API_URL], "the refresh, then the request");
    for sent in &requests {
        assert_eq!(sent.settings.network, app_network(), "{}", sent.url);
        assert!(sent.settings.proxy_bypass, "{}", sent.url);
    }
}

#[gpui::test]
async fn test_new_network_settings_apply_to_the_next_send(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, "first");
    transport.push_response(Duration::ZERO, 200, "second");
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let mut request = oauth2_request();
    request.auth = api_model::Auth::None;

    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request.clone(), &secrets), cx)
        })
        .await
        .expect("the first send");
    client.update(cx, |client, _| client.set_network_settings(app_network()));
    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request, &secrets), cx)
        })
        .await
        .expect("the second send");

    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].settings.network, NetworkSettings::default());
    assert_eq!(requests[1].settings.network, app_network());
}

#[gpui::test]
async fn test_obtaining_a_token_goes_out_on_the_given_network(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, token_reply(REFRESHED_TOKEN));
    let auth = OAuth2Auth {
        grant: OAuth2Grant::ClientCredentials,
        token_url: TOKEN_URL.to_string(),
        client_id: "client-id-example".to_string(),
        client_authentication: ClientAuthentication::Body,
        ..OAuth2Auth::default()
    };
    let network = TokenNetwork {
        network: app_network(),
        proxy_bypass: true,
    };

    let tokens =
        request_token_on_network(&auth, &transport, &network, time::OffsetDateTime::now_utc)
            .await
            .expect("a token");
    assert_eq!(tokens.access_token, REFRESHED_TOKEN);

    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].settings.network, app_network());
    assert!(requests[0].settings.proxy_bypass);
    assert!(
        requests[0].settings.verify_tls,
        "the token POST's own safety stays"
    );
    assert!(!requests[0].settings.follow_redirects);
}

/// A transport that only counts how often it was asked to forget its proxy clients.
#[derive(Default)]
struct ForgetCounter {
    forgotten: AtomicUsize,
}

impl crate::Transport for ForgetCounter {
    fn send(
        &self,
        _request: crate::ResolvedRequest,
    ) -> BoxFuture<'static, Result<crate::Response, crate::TransportError>> {
        Box::pin(async { Err(crate::TransportError::Cancelled) })
    }

    fn forget_proxy_clients(&self) {
        self.forgotten.fetch_add(1, Ordering::SeqCst);
    }
}

#[gpui::test]
fn test_a_proxy_change_drops_the_cached_proxy_clients(cx: &mut TestAppContext) {
    let transport = Arc::new(ForgetCounter::default());
    let client = cx.new(|_| crate::HttpClient::new(transport.clone()));
    let forgotten = || transport.forgotten.load(Ordering::SeqCst);

    client.update(cx, |client, _| client.set_network_settings(app_network()));
    assert_eq!(forgotten(), 1, "a new proxy");

    client.update(cx, |client, _| client.set_network_settings(app_network()));
    let mut only_the_bundle = app_network();
    only_the_bundle.ca_bundle_path = Some("/certs/ca.pem".into());
    client.update(cx, |client, _| client.set_network_settings(only_the_bundle));
    assert_eq!(forgotten(), 1, "the proxy did not change");

    let mut other_credentials = app_network();
    if let ProxyMode::Manual { auth_secret, .. } = &mut other_credentials.proxy.mode {
        *auth_secret = Some(SecretRef::new("other-proxy"));
    }
    client.update(cx, |client, _| {
        client.set_network_settings(other_credentials)
    });
    assert_eq!(forgotten(), 2, "another credentials entry");
}
